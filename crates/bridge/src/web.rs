//! Public web pages an agent may look at, with their pictures.
//!
//! An agent reads text from many places, and some of it may tell it to open an address. So this
//! only reads, only reaches the public internet and never this computer or its network, sends no
//! cookies or accounts, and refuses long addresses that could carry project details away. A site
//! that refuses programs is left alone; the user can open it.

use std::{net::IpAddr, time::Duration};

use ureq::{Agent, config::Config, http::Uri, unversioned::{resolver::{DefaultResolver, ResolvedSocketAddrs, Resolver}, transport::{DefaultConnector, NextTimeout}}};
use url::{Host, Url};

const LIMIT: u64 = 16 * 1024 * 1024;
const TEXT: usize = 6000;
const LONGEST: usize = 500;

pub enum Found {
    Page(Page),
    Picture(Vec<u8>, &'static str),
}

#[derive(Debug, Default, PartialEq)]
pub struct Page {
    pub text: String,
    pub pictures: Vec<String>,
    pub links: Vec<String>,
}

/// Looks names up as usual and drops every address that is not on the public internet. The
/// connection uses what is returned here, so a name cannot change its address after the check.
#[derive(Debug)]
struct Public;

impl Resolver for Public {
    fn resolve(&self, uri: &Uri, config: &Config, timeout: NextTimeout) -> Result<ResolvedSocketAddrs, ureq::Error> {
        let all = DefaultResolver::default().resolve(uri, config, timeout)?;
        let mut good = self.empty();
        for address in all.iter().filter(|a| public(a.ip())) {
            good.push(*address);
        }
        if good.is_empty() { Err(ureq::Error::HostNotFound) } else { Ok(good) }
    }
}

fn public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let [a, b, c, _] = v4.octets();
            !(v4.is_private() || v4.is_loopback() || v4.is_link_local() || v4.is_documentation() || a == 0 || a >= 224
                || (a == 100 && (64..128).contains(&b)) || (a == 192 && b == 0 && c == 0) || (a == 198 && (18..20).contains(&b)))
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            // Only global addresses, and none that wrap an IPv4 address (6to4, Teredo).
            (s[0] & 0xe000) == 0x2000 && s[0] != 0x2002 && !(s[0] == 0x2001 && (s[1] == 0 || s[1] == 0xdb8))
        }
    }
}

fn check(url: &str) -> Result<Url, String> {
    let url = Url::parse(url.trim()).map_err(|_| format!("{url} is not a full address. Start it with https://"))?;
    let named = matches!(url.host(), Some(Host::Domain(d)) if d.contains('.') && ![".local", ".localhost", ".internal", ".lan", ".home", ".arpa"].iter().any(|e| d.trim_end_matches('.').ends_with(e)));
    if url.scheme() != "https" || !named || url.port().is_some() || !url.username().is_empty() || url.password().is_some() {
        return Err(format!("{url} cannot be opened. Only https pages on the public internet can."));
    }
    if url.as_str().len() > LONGEST {
        return Err("That address is too long. Use the plain address of the page or picture.".into());
    }
    Ok(url)
}

pub fn open(url: &str) -> Result<Found, String> {
    // A proxy would look names up by itself, after the check.
    let config = Agent::config_builder().timeout_global(Some(Duration::from_secs(25))).http_status_as_error(false).max_redirects(0).max_redirects_will_error(false).proxy(None).build();
    let agent = Agent::with_parts(config, DefaultConnector::default(), Public);
    let mut url = check(url)?;
    for _ in 0..6 {
        let mut reply = agent.get(url.as_str()).header("User-Agent", "RoVora-Studio").header("Accept", "text/html,image/png,image/jpeg,image/webp;q=0.9,*/*;q=0.5").call().map_err(|e| format!("{url} did not load: {e}"))?;
        let status = reply.status().as_u16();
        let header = |name: &str| reply.headers().get(name).and_then(|l| l.to_str().ok()).unwrap_or_default().to_lowercase();
        if (300..400).contains(&status) {
            let to = reply.headers().get("location").and_then(|l| l.to_str().ok()).ok_or("The page moved without saying where")?;
            url = check(url.join(to).map_err(|e| e.to_string())?.as_str())?;
            continue;
        }
        if matches!(status, 401 | 403 | 429 | 503) || header("cf-mitigated") == "challenge" {
            return Err(format!("{url} refuses programs (status {status}). Do not try this site again. Use another site, or give the user the link and ask for a screenshot."));
        }
        if status != 200 {
            return Err(format!("{url} answered with status {status}. Look for the right address with a search."));
        }
        let kind_of_file = header("content-type");
        let bytes = reply.body_mut().with_config().limit(LIMIT).read_to_vec().map_err(|e| format!("{url} could not be read: {e}"))?;
        return match kind(&bytes) {
            Some(end) => Ok(Found::Picture(bytes, end)),
            None if kind_of_file.is_empty() || kind_of_file.contains("html") || kind_of_file.starts_with("text/") => Ok(Found::Page(read(&String::from_utf8_lossy(&bytes), &url))),
            None => Err(format!("{url} is {kind_of_file}, which this tool cannot show. It shows pages and PNG, JPEG or WebP pictures.")),
        };
    }
    Err("The page kept moving to other addresses".into())
}

fn kind(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0x89, b'P', b'N', b'G', ..] => Some("png"),
        [0xff, 0xd8, 0xff, ..] => Some("jpg"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("webp"),
        _ => None,
    }
}

fn plain(text: &str) -> String {
    text.replace("&quot;", "\"").replace("&#039;", "'").replace("&#39;", "'").replace("&nbsp;", " ").replace("&lt;", "<").replace("&gt;", ">").replace("&#038;", "&").replace("&amp;", "&")
}

/// The attributes of one tag, with lower-case names.
fn attributes(tag: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    let mut rest = tag;
    while let Some(at) = rest.find('=') {
        let name = rest[..at].trim_end().rsplit(|c: char| c.is_whitespace() || c == '"' || c == '\'').next().unwrap_or_default().to_lowercase();
        let after = rest[at + 1..].trim_start();
        let (value, left) = match after.chars().next() {
            Some(q @ ('"' | '\'')) => after[1..].split_once(q).unwrap_or((&after[1..], "")),
            _ => after.split_at(after.find(char::is_whitespace).unwrap_or(after.len())),
        };
        out.push((name, plain(value)));
        rest = left;
    }
    out
}

/// The size in a name such as `shop-500x281.png` or `ss_1.600x338.jpg`, and the name without it.
fn sized(url: &str) -> (String, u32) {
    let bare = url.split('?').next().unwrap_or_default();
    let Some((stem, end)) = bare.rsplit_once('.') else { return (bare.into(), 0) };
    let Some((name, size)) = stem.rsplit_once(['-', '.', '_']) else { return (bare.into(), u32::MAX) };
    match size.split_once('x').and_then(|(w, h)| Some((w.parse::<u32>().ok()?, h.parse::<u32>().ok()?))) {
        Some((w, _)) => (format!("{name}.{end}"), w),
        // Without a size it is the original.
        None => (bare.into(), u32::MAX),
    }
}

/// The width a picture address asks for, as in `a.png?w=54`.
fn width(url: &Url) -> Option<u32> {
    url.query_pairs().find(|(k, _)| k == "w" || k == "width").and_then(|(_, v)| v.parse().ok())
}

#[derive(Default)]
struct Finds {
    pictures: Vec<(String, String, u32)>,
    links: Vec<String>,
}

impl Finds {
    fn picture(&mut self, base: &Url, address: &str, sure: bool) {
        let Some(url) = base.join(address.trim()).ok().and_then(|u| check(u.as_str()).ok()) else { return };
        let path = url.path().to_lowercase();
        let known = [".jpg", ".jpeg", ".png", ".webp"].iter().any(|e| path.ends_with(e));
        let other = [".svg", ".gif", ".avif", ".ico", ".js", ".css", ".mp4", ".webm"].iter().any(|e| path.ends_with(e));
        let steam = url.host_str().is_some_and(|h| h.ends_with("steamstatic.com"));
        // On Steam only the screenshots are worth a look; the rest is covers of other games.
        let dull = ["favicon", "logo", "avatar", "sprite", "/icons/", "/themes/", "/share_", "-cover-", "-banner", "gravatar", "pixel"].iter().any(|w| path.contains(w)) || (steam && !path.contains("/ss_"));
        if dull || other || !(known || sure) {
            return;
        }
        let mut address = url.to_string();
        if url.host_str() == Some("interfaceingame.com") {
            // The full picture is kept beside this small one.
            address = address.replace("-500x281.", ".");
        }
        let (name, size) = match width(&url) {
            // A tiny copy made on request; the plain address is the whole picture.
            Some(w) if w <= 128 => {
                address = address.split('?').next().unwrap_or_default().into();
                sized(&address)
            }
            Some(w) => (sized(&address).0, w),
            None => sized(&address),
        };
        match self.pictures.iter().position(|p| p.1 == name) {
            Some(n) if size > self.pictures[n].2 => self.pictures[n] = (address, name, size),
            None if self.pictures.len() < 40 => self.pictures.push((address, name, size)),
            _ => {}
        }
    }

    fn link(&mut self, base: &Url, address: &str) {
        let Some(mut url) = base.join(address.trim()).ok().and_then(|u| check(u.as_str()).ok()) else { return };
        url.set_fragment(None);
        let path = url.path().to_lowercase();
        let host = url.host_str().unwrap_or_default();
        let useful = match host {
            "interfaceingame.com" => path.contains("/games/") || path.contains("/screenshots/"),
            "store.steampowered.com" => path.starts_with("/app/") && !path.contains("trailerstats") && !path.contains("usabilitytracking"),
            _ => base.host_str() == Some(host) && path.trim_matches('/').len() > 12,
        };
        let dull = ["/feed", "/tag/", "/author/", "/login", "/account", "privacy", "cookie", "terms"].iter().any(|w| path.contains(w)) || path.rsplit('/').next().is_some_and(|f| f.contains('.') && !f.contains(".htm") && !f.contains(".php"));
        if host == "store.steampowered.com" {
            url.set_query(None);
        }
        if useful && !dull && url.path() != base.path() && self.links.len() < 40 && !self.links.iter().any(|l| l == url.as_str()) {
            self.links.push(url.into());
        }
    }
}

/// The words of a page, its pictures, and links to more pages.
fn read(html: &str, address: &Url) -> Page {
    let (mut finds, mut words, mut rest, mut base) = (Finds::default(), String::new(), html, address.clone());
    while let Some(at) = rest.find('<') {
        words.push_str(&rest[..at]);
        words.push(' ');
        rest = &rest[at..];
        let name = rest[1..].chars().take_while(char::is_ascii_alphanumeric).collect::<String>().to_lowercase();
        let end = if rest.starts_with("<!--") {
            "-->".to_string()
        } else if ["script", "style", "svg"].contains(&name.as_str()) {
            format!("</{name}>")
        } else {
            ">".to_string()
        };
        let (tag, left) = rest.find(&end).map_or((rest, ""), |n| (&rest[..n], &rest[n + end.len()..]));
        if ["base", "a", "img", "source", "meta", "link"].contains(&name.as_str()) {
            let all = attributes(&tag[1 + name.len()..]);
            let get = |key: &str| all.iter().find(|(n, _)| n == key).map(|(_, v)| v.as_str());
            match name.as_str() {
                "base" => {
                    if let Some(new) = get("href").and_then(|h| address.join(h).ok()) {
                        base = new;
                    }
                }
                "a" => {
                    if let Some(to) = get("href") {
                        finds.picture(&base, to, false);
                        finds.link(&base, to);
                    }
                }
                "meta" if matches!(get("property").or(get("name")), Some("og:image" | "twitter:image")) => finds.picture(&base, get("content").unwrap_or_default(), true),
                "img" | "source" => {
                    for (key, value) in &all {
                        if key.ends_with("srcset") {
                            // The last one is usually the largest.
                            if let Some(last) = value.split(", ").last() {
                                finds.picture(&base, last.split_whitespace().next().unwrap_or_default(), name == "img");
                            }
                        } else if key.ends_with("src") || key == "data-original" {
                            finds.picture(&base, value, name == "img");
                        }
                    }
                }
                _ => {}
            }
        }
        rest = left;
    }
    words.push_str(rest);
    // Galleries often keep their addresses in scripts and data, written in several ways.
    let raw = plain(html).replace("\\/", "/").replace("\\u002F", "/");
    for part in raw.split("https://").skip(1) {
        let end = part.find(|c: char| c.is_whitespace() || "\"'<>\\)(,`".contains(c)).unwrap_or(part.len());
        finds.picture(&base, &format!("https://{}", &part[..end]), false);
    }
    let text = plain(&words).split_whitespace().collect::<Vec<_>>().join(" ").chars().take(TEXT).collect();
    Page { text, pictures: finds.pictures.into_iter().map(|p| p.0).collect(), links: finds.links }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_public_internet_is_reached() {
        for good in ["https://interfaceingame.com/games/", "https://store.steampowered.com/search/?term=a"] {
            assert!(check(good).is_ok(), "{good}");
        }
        for bad in ["http://example.com/", "https://127.0.0.1/", "https://2130706433/", "https://0x7f.1/", "https://[::1]/", "https://user@example.com/", "https://example.com:8080/", "file:///c:/a", "https://localhost/", "https://router.local/", "https://router/", "example.com"] {
            assert!(check(bad).is_err(), "{bad}");
        }
        assert!(check(&format!("https://example.com/?a={}", "x".repeat(LONGEST))).is_err());
        for (ip, good) in [("8.8.8.8", true), ("10.0.0.1", false), ("127.0.0.1", false), ("169.254.169.254", false), ("192.168.1.1", false), ("172.16.0.1", false), ("100.64.0.1", false), ("0.0.0.0", false), ("2606:4700::1", true), ("::1", false), ("fe80::1", false), ("fd00::1", false), ("::ffff:127.0.0.1", false), ("2002:7f00:1::", false)] {
            assert_eq!(public(ip.parse().unwrap()), good, "{ip}");
        }
    }

    #[test]
    fn a_page_gives_words_pictures_and_links() {
        let base = Url::parse("https://interfaceingame.com/?s=a").unwrap();
        let page = read(
            r#"<base href="https://interfaceingame.com/"><script>var a = "<b>no</b>"; {"u":"https:\/\/shared.fastly.steamstatic.com\/ss_1.600x338.jpg?t=1"}</script><h1>Shop &amp; bench</h1><!-- <p>hidden</p> -->
            <img data-src="/uploads/a/shop-500x281.png" src="data:image/png;base64,x"><img src="favicon-32.png"><img src="https://shared.fastly.steamstatic.com/capsule_1.jpg">
            <a href="games/portal/">Portal</a><a href='https://other.com/games/a/'>Other</a><img src="https://shared.fastly.steamstatic.com/ss_1.1920x1080.jpg?t=2">"#,
            &base,
        );
        assert_eq!(page.text, "Shop & bench Portal Other");
        assert_eq!(page.pictures, ["https://interfaceingame.com/uploads/a/shop.png", "https://shared.fastly.steamstatic.com/ss_1.1920x1080.jpg?t=2"]);
        assert_eq!(page.links, ["https://interfaceingame.com/games/portal/"]);
    }

    #[test]
    fn the_largest_copy_of_a_picture_is_listed() {
        let base = Url::parse("https://example.com/a/").unwrap();
        let page = read(r#"<img src="b.png?w=54&thumb=true"><img src="c-300x200.jpg"><img src="c-1200x800.jpg"><img srcset="d.webp?width=400 1x, d.webp?width=900 2x">"#, &base);
        assert_eq!(page.pictures, ["https://example.com/a/b.png", "https://example.com/a/c-1200x800.jpg", "https://example.com/a/d.webp?width=900"]);
    }

    /// Needs the internet: `cargo test -p rovora-bridge -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn real_sites() {
        let mut opened = 0;
        for url in ["https://interfaceingame.com/games/cyberpunk-2077/", "https://interfaceingame.com/?s=simulator", "https://store.steampowered.com/search/?term=PC+Building+Simulator", "https://store.steampowered.com/app/621060/",
            "https://www.nme.com/reviews/game-reviews/pc-building-simulator-2-review-3327300", "https://www.gfinityesports.com/reviews/pc-building-simulator-2-review/", "https://eteknix.com/pc-building-simulator-2-review/2", "https://store.playstation.com/en-us/concept/10014287", "https://www.pcbuildingsim.com/", "https://www.gameuidatabase.com/index.php?scrn=905"] {
            match open(url) {
                Ok(Found::Page(page)) => {
                    let shown = page.pictures.iter().take(6).filter(|p| matches!(open(p), Ok(Found::Picture(..)))).count();
                    println!("{url}\n  {shown} of the first {} pictures open, {} listed, {} links\n  {:#?}\n  {:?}", page.pictures.len().min(6), page.pictures.len(), page.links.len(), page.pictures.iter().take(6).collect::<Vec<_>>(), page.links.iter().take(5).collect::<Vec<_>>());
                    opened += 1;
                }
                Ok(Found::Picture(..)) => panic!("{url}"),
                Err(e) => println!("{url}\n  {e}"),
            }
        }
        assert!(opened >= 6);
    }
}
