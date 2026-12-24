//! Supervised child processes that speak newline-delimited JSON.

use std::{
    collections::VecDeque,
    ffi::OsStr,
    io::{self, BufRead, BufReader, Write},
    path::Path,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{Arc, Mutex},
    thread,
};

use serde_json::Value;

/// Kills the child and everything it started when dropped, including if RoVora itself crashes.
#[cfg(windows)]
mod job {
    use std::{io, mem, os::windows::io::AsRawHandle, process::Child, ptr};
    use windows_sys::Win32::{
        Foundation::{CloseHandle, HANDLE},
        System::JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_EXTENDED_LIMIT_INFORMATION,
            JobObjectExtendedLimitInformation, SetInformationJobObject,
        },
    };

    pub struct Job(HANDLE);
    // SAFETY: a job handle is a process-wide kernel handle with no thread affinity.
    unsafe impl Send for Job {}
    unsafe impl Sync for Job {}

    impl Job {
        pub fn holding(child: &Child) -> io::Result<Self> {
            // SAFETY: `info` is a properly sized, zero-initialised C struct, and both handles are live here.
            unsafe {
                let handle = CreateJobObjectW(ptr::null(), ptr::null());
                if handle.is_null() {
                    return Err(io::Error::last_os_error());
                }
                let job = Job(handle);
                let mut info: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = mem::zeroed();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let size = mem::size_of_val(&info) as u32;
                if SetInformationJobObject(handle, JobObjectExtendedLimitInformation, (&raw const info).cast(), size) == 0
                    || AssignProcessToJobObject(handle, child.as_raw_handle() as HANDLE) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(job)
            }
        }
    }
    impl Drop for Job {
        fn drop(&mut self) {
            // SAFETY: the handle was created by us and is closed once.
            unsafe { CloseHandle(self.0) };
        }
    }
}

pub fn command(program: impl AsRef<OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut command = Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    command
}

#[derive(Debug)]
pub enum Line {
    Json(Value),
    /// Output that was not JSON, e.g. a startup banner.
    Text(String),
    /// Always the last item. Carries the end of stderr.
    Closed(String),
}

pub struct JsonProcess {
    child: Mutex<Child>,
    stdin: Mutex<Option<ChildStdin>>,
    #[cfg(windows)]
    _job: Option<job::Job>,
}

const STDERR_LINES: usize = 20;

impl JsonProcess {
    pub fn spawn(mut command: Command) -> io::Result<(Arc<Self>, async_channel::Receiver<Line>)> {
        let mut child = command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
        #[cfg(windows)]
        let job = job::Job::holding(&child).ok();
        let stdin = child.stdin.take();
        let stdout = child.stdout.take().expect("stdout was piped");
        let stderr = child.stderr.take().expect("stderr was piped");
        let tail = Arc::new(Mutex::new(VecDeque::new()));
        let errors = tail.clone();
        let drain = thread::spawn(move || {
            for line in BufReader::new(stderr).split(b'\n').map_while(Result::ok) {
                let mut tail = errors.lock().unwrap();
                if tail.len() == STDERR_LINES {
                    tail.pop_front();
                }
                tail.push_back(String::from_utf8_lossy(&line).trim_end().to_string());
            }
        });
        let (tx, rx) = async_channel::unbounded();
        thread::spawn(move || {
            for line in BufReader::new(stdout).split(b'\n').map_while(Result::ok) {
                let text = String::from_utf8_lossy(&line);
                let text = text.trim();
                if text.is_empty() {
                    continue;
                }
                let item = serde_json::from_str(text).map_or_else(|_| Line::Text(text.to_string()), Line::Json);
                if tx.send_blocking(item).is_err() {
                    return;
                }
            }
            let _ = drain.join();
            let end = tail.lock().unwrap().iter().cloned().collect::<Vec<_>>().join("\n");
            let _ = tx.send_blocking(Line::Closed(end));
        });
        let process = Self {
            child: Mutex::new(child),
            stdin: Mutex::new(stdin),
            #[cfg(windows)]
            _job: job,
        };
        Ok((Arc::new(process), rx))
    }

    pub fn send(&self, message: &Value) -> io::Result<()> {
        let mut guard = self.stdin.lock().unwrap();
        let stdin = guard.as_mut().ok_or_else(|| io::Error::new(io::ErrorKind::BrokenPipe, "the process was stopped"))?;
        let mut line = message.to_string();
        line.push('\n');
        stdin.write_all(line.as_bytes())?;
        stdin.flush()
    }

    pub fn stop(&self) {
        self.stdin.lock().unwrap().take();
        let mut child = self.child.lock().unwrap();
        let _ = child.kill();
        let _ = child.wait();
    }
}

impl Drop for JsonProcess {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Finds an executable by name on PATH.
pub fn on_path(name: &str) -> Option<std::path::PathBuf> {
    let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
    std::env::split_paths(&std::env::var_os("PATH")?).map(|dir| dir.join(&file)).find(|p| Path::is_file(p))
}
