// Times the real window with a very long chat, many 3D models and many pictures.
//   cargo build --release --features driver,gpui-kit/driver-in-release --target-dir target/perf
//   node tests/speed.mjs [program] [new folder for pictures and data]
// Add --check to fail when a frame takes longer than 60 per second allow.
import { execFileSync, spawn } from 'node:child_process'
import { mkdtempSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { createInterface } from 'node:readline'

const args = process.argv.slice(2).filter(a => a !== '--check')
const program = resolve(args[0] ?? 'target/perf/release/rovora-studio.exe')
const out = args[1] ? resolve(args[1]) : mkdtempSync(join(tmpdir(), 'rovora-speed-'))
execFileSync(process.execPath, [join(import.meta.dirname, 'heavy.mjs'), out], { stdio: ['ignore', 'inherit', 'ignore'] })

const app = spawn(program, ['--project', join(out, 'Heavy')], {
    env: { ...process.env, ROVORA_DATA: join(out, 'data'), ROVORA_LIBRARY: join(out, 'library'), ROVORA_PRETEND_BUSY: '1', GPUI_KIT_DRIVER: 'stdin', GPUI_KIT_DRIVER_SIZE: '1360x860' },
    stdio: ['pipe', 'pipe', 'pipe'],
})
let lines = []
createInterface({ input: app.stderr }).on('line', l => lines.push(l))
const answers = createInterface({ input: app.stdout })[Symbol.asyncIterator]()
async function step(text) {
    app.stdin.write(text + '\n')
    const { value } = await answers.next()
    if (!value?.startsWith('{"ok":true')) console.log(`FAILED ${text} -> ${value}`), process.exitCode = 1
}
const memory = () => Number(execFileSync('powershell', ['-NoProfile', '-Command', `[int]((Get-Process -Id ${app.pid}).PrivateMemorySize64 / 1MB)`]).toString())
const sleep = ms => new Promise(done => setTimeout(done, ms))

const slow = []
async function phase(name, during, seconds = 4) {
    await sleep(700)
    lines = []
    const until = Date.now() + seconds * 1000
    while (Date.now() < until) await during()
    const seen = lines.map(l => /^frames: (\d+) per second, building one takes ([\d.]+) ms, 99% ([\d.]+) ms, longest ([\d.]+)/.exec(l)?.slice(1).map(Number)).filter(Boolean)
    const mean = i => seen.reduce((sum, s) => sum + s[i], 0) / (seen.length || 1)
    const [rate, build, tail, longest] = [mean(0), mean(1), Math.max(0, ...seen.map(s => s[2])), Math.max(0, ...seen.map(s => s[3]))]
    if (seen.length && build > 1000 / 60 / 2) slow.push(name)
    console.log(`${name.padEnd(26)} ${seen.length ? `${rate.toFixed(0).padStart(4)} fps  mean ${build.toFixed(1).padStart(6)} ms  99% ${tail.toFixed(1).padStart(6)} ms  longest ${longest.toFixed(1).padStart(6)} ms` : 'no frames were needed'.padEnd(62)}  ${memory()} MB`)
}

try {
    await step('wait 4000')
    await phase('empty chat', () => sleep(200), 2)
    // The only chat in the sidebar.
    await step('click 110 414')
    await phase('long chat, agent works', () => sleep(200))
    await step(`screenshot ${join(out, 'chat.png').replaceAll('\\', '/')}`)
    await phase('long chat, scrolling up', () => step('scroll 750 400 0 900'), 6)
    await step(`screenshot ${join(out, 'scrolled.png').replaceAll('\\', '/')}`)
    await step('click label:"Assets"')
    await phase('assets', () => sleep(200))
    await phase('assets, scrolling', () => step('scroll 750 500 0 -300'))
    await step(`screenshot ${join(out, 'assets.png').replaceAll('\\', '/')}`)
    for (const page of ['Design', 'Code', 'Changes', 'Skills']) {
        await step(`click label:"${page}"`)
        await phase(page.toLowerCase(), () => sleep(200), 2)
    }
    await sleep(12000)
    console.log(`after a rest ${memory()} MB`)
} finally {
    app.kill()
}
if (process.argv.includes('--check') && slow.length) {
    console.log(`Too slow: ${slow.join(', ')}`)
    process.exitCode = 1
}
console.log(out)
