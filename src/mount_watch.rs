use iced::{Subscription, futures::SinkExt};
use std::path::PathBuf;
use tokio::io::{Interest, unix::AsyncFd};

pub fn subscription(folders: &[PathBuf]) -> Subscription<Vec<PathBuf>> {
    let roots: Vec<_> = folders
        .iter()
        .filter(|root| {
            ["/run/media", "/media", "/mnt"]
                .iter()
                .any(|base| root.starts_with(base))
        })
        .cloned()
        .collect();
    if roots.is_empty() {
        return Subscription::none();
    }
    Subscription::run_with(roots, |roots| changes(roots.clone()))
}

// A directory watch stays on the old inode when a filesystem is mounted over it.
// Linux reports mount namespace changes as POLLPRI on an open mountinfo file.
fn changes(roots: Vec<PathBuf>) -> impl iced::futures::Stream<Item = Vec<PathBuf>> {
    iced::stream::channel(1, async move |mut sender| {
        let path = "/proc/self/mountinfo";
        // File owns a stable descriptor for the lifetime of the registration.
        #[allow(deprecated)]
        let Ok(fd) = std::fs::File::open(path)
            .and_then(|file| AsyncFd::with_interest(file, Interest::PRIORITY))
        else {
            return;
        };
        let Ok(initial) = std::fs::read(path) else {
            return;
        };
        let mut previous = covering_mounts(&roots, &String::from_utf8_lossy(&initial));
        while let Ok(mut ready) = fd.ready(Interest::PRIORITY).await {
            ready.clear_ready();
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
            let Ok(info) = std::fs::read(path) else {
                continue;
            };
            let current = covering_mounts(&roots, &String::from_utf8_lossy(&info));
            let changed: Vec<_> = roots
                .iter()
                .zip(previous.iter().zip(&current))
                .filter(|(_, (old, new))| old != new)
                .map(|(root, _)| root.clone())
                .collect();
            previous = current;
            if !changed.is_empty() && sender.send(changed).await.is_err() {
                break;
            }
        }
    })
}

fn covering_mounts(roots: &[PathBuf], info: &str) -> Vec<Vec<u64>> {
    let mut ids = vec![Vec::new(); roots.len()];
    for line in info.lines() {
        let mut fields = line.split_ascii_whitespace();
        let Some(id) = fields.next().and_then(|v| v.parse::<u64>().ok()) else {
            continue;
        };
        let Some(path) = fields.nth(3) else { continue };
        let path = path
            .replace("\\040", " ")
            .replace("\\011", "\t")
            .replace("\\012", "\n")
            .replace("\\134", "\\");
        for (root, group) in roots.iter().zip(&mut ids) {
            if root.starts_with(&path) {
                group.push(id);
            }
        }
    }
    ids
}

#[test]
fn replacement_changes_only_roots_on_the_replaced_volume() {
    let roots = ["/media/My Disk/Library".into(), "/media/My Diskette".into()];
    let info = "1 0 0:1 / / rw\n2 1 8:0 / /media/My\\040Disk rw";
    assert_eq!(covering_mounts(&roots, info), [vec![1, 2], vec![1]]);
    assert_eq!(
        covering_mounts(&roots, &info.replace("2 1 ", "3 1 ")),
        [vec![1, 3], vec![1]]
    );
    assert_eq!(
        covering_mounts(&roots, info.lines().next().unwrap()),
        [vec![1], vec![1]]
    );
}
