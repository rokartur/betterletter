//! Pictures that messages show from the network, fetched once the user lets them. They stay in a folder beside the mail:
//! the sender learns of the first reading only, and the message looks the same without a connection.

use std::collections::HashMap;
use std::collections::hash_map::{DefaultHasher, Entry};
use std::hash::{Hash as _, Hasher as _};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, SystemTime};

use gpui_kit::{App, AppContext as _, Context, Entity, Global, ImageSource, SharedString, Task};

use crate::post::Post;

/// Newsletters show dozens; more at once would not make them come faster.
const WORKERS: usize = 6;
const KEPT: Duration = Duration::from_secs(60 * 60 * 24 * 60);
/// How a picture starts in readable HTML.
const TAG: &str = "<img src=\"";

#[derive(Clone, Debug, PartialEq)]
pub enum Picture {
    Coming,
    Here(PathBuf),
    Failed,
}

pub struct Pictures {
    folder: PathBuf,
    known: HashMap<SharedString, Picture>,
    asks: async_channel::Sender<(SharedString, PathBuf)>,
    _answers: Task<()>,
}

struct Handle(Entity<Pictures>);

impl Global for Handle {}

impl Pictures {
    pub fn install(home: &Path, cx: &mut App) {
        let folder = home.join("pictures");
        let (asks, asked) = async_channel::unbounded::<(SharedString, PathBuf)>();
        let (answer, answers) = async_channel::unbounded();
        for _ in 0..WORKERS {
            let (asked, answer) = (asked.clone(), answer.clone());
            std::thread::spawn(move || {
                while let Ok((address, path)) = asked.recv_blocking() {
                    let _ = answer.send_blocking((address.clone(), fetch(&address, &path)));
                }
            });
        }
        let old = folder.clone();
        std::thread::spawn(move || drop_old(&old));
        let pictures = cx.new(|cx| Pictures {
            folder,
            known: HashMap::new(),
            asks,
            _answers: cx.spawn(async move |this, cx| {
                while let Ok(first) = answers.recv().await {
                    let mut all = vec![first];
                    while let Ok(more) = answers.try_recv() {
                        all.push(more);
                    }
                    let told = this.update(cx, |this: &mut Pictures, cx| {
                        this.known.extend(all);
                        cx.notify();
                    });
                    if told.is_err() {
                        break;
                    }
                }
            }),
        });
        cx.set_global(Handle(pictures));
    }

    pub fn of(cx: &App) -> Entity<Pictures> {
        cx.global::<Handle>().0.clone()
    }

    /// The picture at `address`; the first call sends for it, unless the user wants no traffic now.
    pub fn want(&mut self, address: &SharedString, cx: &mut Context<Pictures>) -> Picture {
        if !self.known.contains_key(address) && Post::of(cx).read(cx).is_offline() && !self.folder.join(name(address)).exists() {
            return Picture::Failed;
        }
        match self.known.entry(address.clone()) {
            Entry::Occupied(known) => known.get().clone(),
            Entry::Vacant(new) => {
                let path = self.folder.join(name(address));
                let picture = if path.exists() {
                    Picture::Here(path)
                } else {
                    let _ = self.asks.try_send((address.clone(), path));
                    Picture::Coming
                };
                new.insert(picture).clone()
            }
        }
    }

    /// Those of these pictures that did not come are sent for once more at the next `want`.
    pub fn try_again(&mut self, addresses: &[SharedString]) {
        self.known.retain(|address, picture| *picture != Picture::Failed || !addresses.contains(address));
    }
}

/// The addresses of all pictures in readable HTML: on the network, in the message (`cid:`) and in the text itself (`data:`).
pub fn addresses(html: &str) -> Vec<SharedString> {
    let mut found: Vec<SharedString> = Vec::new();
    for rest in html.split(TAG).skip(1) {
        let address = address(rest);
        if !found.contains(&address) {
            found.push(address);
        }
    }
    found
}

pub fn is_from_network(address: &str) -> bool {
    address.starts_with("http")
}

/// The text with their descriptions in the place of these pictures.
pub fn described(html: &str, missing: &[SharedString]) -> String {
    let mut out = String::with_capacity(html.len());
    let mut texts = html.split(TAG);
    out += texts.next().unwrap_or_default();
    for rest in texts {
        // Inside of an attribute this sign is written as `&gt;`.
        let (tag, after) = rest.split_once('>').unwrap_or((rest, ""));
        if missing.contains(&address(tag)) {
            out += tag.split_once(" alt=\"").and_then(|(_, words)| words.split('"').next()).unwrap_or_default();
        } else {
            out += &format!("{TAG}{tag}>");
        }
        out += after;
    }
    out
}

/// What stands after `TAG` up to the end of the address.
fn address(rest: &str) -> SharedString {
    rest.split('"').next().unwrap_or_default().replace("&amp;", "&").into()
}

/// What stands where a picture is still to come: nothing, so that the text does not wait.
pub fn nothing() -> ImageSource {
    ImageSource::Custom(Arc::new(|_, _| None))
}

fn name(address: &str) -> String {
    let mut hasher = DefaultHasher::new();
    address.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn fetch(address: &str, path: &Path) -> Picture {
    let kept = || -> Result<(), String> {
        let bytes = betterletter_core::http::picture(address, Duration::from_secs(30)).map_err(|error| error.to_string())?;
        std::fs::create_dir_all(path.parent().expect("a folder of its own")).map_err(|error| error.to_string())?;
        std::fs::write(path, bytes).map_err(|error| error.to_string())
    };
    match kept() {
        Ok(()) => Picture::Here(path.to_path_buf()),
        Err(_) => Picture::Failed,
    }
}

fn drop_old(folder: &Path) {
    let Ok(files) = std::fs::read_dir(folder) else { return };
    let limit = SystemTime::now() - KEPT;
    for file in files.flatten() {
        if file.metadata().and_then(|data| data.modified()).is_ok_and(|changed| changed < limit) {
            let _ = std::fs::remove_file(file.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{addresses, described, is_from_network, name};

    #[test]
    fn finds_each_address_once() {
        let html = r#"<p><img src="https://a.example/x.png?a=1&amp;b=2" width="3"><img src="cid:logo"></p><img src="https://a.example/x.png?a=1&amp;b=2">"#;
        assert_eq!(addresses(html), ["https://a.example/x.png?a=1&b=2", "cid:logo"]);
        assert!(is_from_network(&addresses(html)[0]) && !is_from_network(&addresses(html)[1]));
    }

    #[test]
    fn a_picture_that_does_not_come_gives_way_to_its_description() {
        let html = r#"<p>Hi <a href="https://a.example"><img src="https://a.example/x.png?a=1&amp;b=2" width="3" alt="Our &gt; shop"></a> there <img src="cid:logo" alt="Logo"><img src="https://a.example/open.gif"></p>"#;
        let missing = ["https://a.example/x.png?a=1&b=2".into(), "https://a.example/open.gif".into()];
        assert_eq!(described(html, &missing), r#"<p>Hi <a href="https://a.example">Our &gt; shop</a> there <img src="cid:logo" alt="Logo"></p>"#);
        assert_eq!(described(html, &[]), html);
    }

    #[test]
    fn a_picture_keeps_its_file_name() {
        assert_eq!(name("https://a.example"), name("https://a.example"));
        assert_ne!(name("https://a.example/1"), name("https://a.example/2"));
    }
}
