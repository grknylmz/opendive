//! Model files: what each Mac needs, finding copies other apps already downloaded, and
//! downloading with resume and a checksum.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use crate::config::home;

pub struct File {
    pub name: &'static str,
    pub url: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

pub struct Package {
    pub id: &'static str,
    pub name: &'static str,
    pub note: &'static str,
    /// Memory (GB) from which this planner is the recommended one; 0 for the decision model.
    pub from_gb: u64,
    pub files: &'static [File],
    /// Index of the picture projector in `files`, when it has one.
    pub projector: Option<usize>,
}

macro_rules! hf {
    ($repo:literal, $rev:literal, $name:literal, $size:literal, $sha:literal) => {
        File { name: $name, url: concat!("https://huggingface.co/", $repo, "/resolve/", $rev, "/", $name), size: $size, sha256: $sha }
    };
}

/// All Apache-2.0, pinned to a revision.
pub const PACKAGES: &[Package] = &[
    Package {
        id: "decision",
        name: "H2O-Lightning 4B",
        note: "Decides close calls. Always runs on this Mac",
        from_gb: 0,
        files: &[hf!("h2oai/h2o-lightning-4b-gguf", "7b02f9d44f34355cdcc7388704154f546aa5dedd", "h2o-lightning-4b-Q4_K_M.gguf", 2_708_809_024, "5a2c555d7222bc1465fd3282abbcda7540f39f90facabe80dcc44c6e22bd48e4")],
        projector: None,
    },
    Package {
        id: "qwen4-35b",
        name: "Qwen4 35B",
        note: "Best results. For Macs with 48 GB or more",
        from_gb: 48,
        files: &[
            hf!("ggml-org/Qwen4-35B-A3B-GGUF", "3491e7cd686ae33d406931faf76db98fc6cb9c06", "Qwen4-35B-A3B-Q4_K_M-00001-of-00003.gguf", 10_948_032, "3541f3a49fa532033534566924d059f408365636fb0bb7e43743e3a1868e972c"),
            hf!("ggml-org/Qwen4-35B-A3B-GGUF", "3491e7cd686ae33d406931faf76db98fc6cb9c06", "Qwen4-35B-A3B-Q4_K_M-00002-of-00003.gguf", 27_989_660_224, "5adee87dac6970b651dae0221d822f8ffbe99f3dbd49b9f654c750ae091a0634"),
            hf!("ggml-org/Qwen4-35B-A3B-GGUF", "3491e7cd686ae33d406931faf76db98fc6cb9c06", "Qwen4-35B-A3B-Q4_K_M-00003-of-00003.gguf", 4_897_230_240, "70d8ede707bb6c36bdd91c3d728b76378e61a991177cdcc7b65bee70dde5f5e7"),
            hf!("ggml-org/Qwen4-35B-A3B-GGUF", "3491e7cd686ae33d406931faf76db98fc6cb9c06", "mmproj-Qwen4-35B-A3B-Q8_0.gguf", 614_194_208, "a9a7a9f782a7865bf7df063814d0c7914d4c726979c397f9bcad7bd8a79cc491"),
        ],
        projector: Some(3),
    },
    Package {
        id: "qwen3.5-9b",
        name: "Qwen3.5 9B",
        note: "Good for everyday requests. For Macs with 24 to 36 GB",
        from_gb: 24,
        files: &[hf!("unsloth/Qwen3.5-9B-GGUF", "3885219b6810b007914f3a7950a8d1b469d598a5", "Qwen3.5-9B-Q4_K_M.gguf", 5_680_522_464, "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8")],
        projector: None,
    },
    Package {
        id: "qwen3.5-4b",
        name: "Qwen3.5 4B",
        note: "Simple requests only. For Macs with 16 GB",
        from_gb: 16,
        files: &[hf!("unsloth/Qwen3.5-4B-GGUF", "e87f176479d0855a907a41277aca2f8ee7a09523", "Qwen3.5-4B-Q4_K_M.gguf", 2_740_937_888, "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4")],
        projector: None,
    },
];

pub fn package(id: &str) -> Option<&'static Package> {
    PACKAGES.iter().find(|p| p.id == id)
}

pub fn memory_gb() -> u64 {
    let mut v: u64 = 0;
    let mut n = std::mem::size_of::<u64>();
    unsafe { libc::sysctlbyname(c"hw.memsize".as_ptr(), &mut v as *mut u64 as *mut _, &mut n, std::ptr::null_mut(), 0) };
    v >> 30
}

pub fn recommended(gb: u64) -> &'static str {
    PACKAGES.iter().filter(|p| p.from_gb > 0 && p.from_gb <= gb).max_by_key(|p| p.from_gb).map(|p| p.id).unwrap_or("qwen3.5-4b")
}

/// Folders where other apps keep the same files.
fn elsewhere() -> Vec<PathBuf> {
    if std::env::var_os("OPENDIVE_ONLY_OWN_MODELS").is_some() {
        return vec![];
    }
    let h = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
    vec![h.join("Library/Application Support/LocalLLM/models"), h.join(".lmstudio/models"), h.join(".cache/huggingface/hub"), h.join("Library/Application Support/OpenDive/models")]
}

fn search(dir: &Path, f: &File, depth: u32) -> Option<PathBuf> {
    let direct = dir.join(f.name);
    if std::fs::metadata(&direct).is_ok_and(|m| m.len() == f.size) {
        return Some(direct);
    }
    if depth == 0 {
        return None;
    }
    std::fs::read_dir(dir).ok()?.flatten().filter(|e| e.path().is_dir()).find_map(|e| search(&e.path(), f, depth - 1))
}

pub fn locate(f: &File) -> Option<PathBuf> {
    search(&home().join("models"), f, 0).or_else(|| elsewhere().iter().find_map(|d| search(d, f, 4)))
}

/// The files of an installed package.
pub fn installed(id: &str) -> Option<Vec<PathBuf>> {
    let files: Vec<PathBuf> = package(id)?.files.iter().map(locate).collect::<Option<_>>()?;
    // Parts of a split model must sit together.
    let dirs: std::collections::HashSet<_> = files.iter().filter(|p| p.to_string_lossy().contains("-of-")).map(|p| p.parent().map(Path::to_path_buf)).collect();
    (dirs.len() <= 1).then_some(files)
}

#[derive(Default)]
pub struct Downloads {
    cancel: Mutex<std::collections::HashMap<String, Arc<AtomicBool>>>,
}

impl Downloads {
    pub fn cancel(&self, id: &str) {
        if let Some(c) = self.cancel.lock().unwrap().get(id) {
            c.store(true, Ordering::SeqCst);
        }
    }

    pub fn running(&self, id: &str) -> bool {
        self.cancel.lock().unwrap().contains_key(id)
    }

    /// Downloads what is missing; `progress(done, total)` is called a few times a second.
    pub async fn run(&self, http: reqwest::Client, id: &str, progress: impl Fn(u64, u64)) -> Result<(), String> {
        let p = package(id).ok_or("unknown model")?;
        let stop = Arc::new(AtomicBool::new(false));
        if self.cancel.lock().unwrap().insert(id.into(), stop.clone()).is_some() {
            return Err("already downloading".into());
        }
        let r = self.fetch(http, p, stop, progress).await;
        self.cancel.lock().unwrap().remove(id);
        r
    }

    async fn fetch(&self, http: reqwest::Client, p: &Package, stop: Arc<AtomicBool>, progress: impl Fn(u64, u64)) -> Result<(), String> {
        let dir = home().join("models");
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let total: u64 = p.files.iter().map(|f| f.size).sum();
        let missing: u64 = p.files.iter().filter(|f| locate(f).is_none()).map(|f| f.size).sum();
        if free_bytes(&dir).is_some_and(|b| b < missing + (2 << 30)) {
            return Err(format!("There is not enough free disk space: {:.1} GB are needed", missing as f64 / 1e9));
        }
        let mut before = 0;
        for f in p.files {
            if locate(f).is_none() {
                download(&http, f.url, &dir.join(f.name), f.size, f.sha256, &stop, |n| progress(before + n, total)).await?;
            }
            before += f.size;
            progress(before, total);
        }
        Ok(())
    }
}

fn free_bytes(p: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(p.as_os_str().as_encoded_bytes()).ok()?;
    let mut s: libc::statfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statfs(c.as_ptr(), &mut s) } == 0).then(|| s.f_bavail * s.f_bsize as u64)
}

pub async fn download(http: &reqwest::Client, url: &str, to: &Path, size: u64, sha: &str, stop: &AtomicBool, progress: impl Fn(u64)) -> Result<(), String> {
    use futures_util::StreamExt;
    let part = to.with_extension("part");
    let mut tries = 0;
    loop {
        let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
        if have > size {
            let _ = std::fs::remove_file(&part);
            continue;
        }
        if have < size {
            let one = async {
                let r = http.get(url).header("range", format!("bytes={have}-")).send().await.map_err(|_| "The download server cannot be reached".to_string())?;
                let s = r.status().as_u16();
                if s != 206 && !(s == 200 && have == 0) {
                    if s == 200 {
                        let _ = std::fs::remove_file(&part);
                    }
                    return Err(format!("The download server answered with error {s}"));
                }
                let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&part).map_err(|e| e.to_string())?;
                let mut n = have;
                let mut last = std::time::Instant::now();
                let mut body = r.bytes_stream();
                loop {
                    if stop.load(Ordering::SeqCst) {
                        return Err("cancelled".into());
                    }
                    match tokio::time::timeout(std::time::Duration::from_secs(30), body.next()).await {
                        Ok(None) => break,
                        Ok(Some(Ok(b))) => {
                            f.write_all(&b).map_err(|e| e.to_string())?;
                            n += b.len() as u64;
                            if last.elapsed().as_millis() > 250 {
                                last = std::time::Instant::now();
                                progress(n);
                            }
                        }
                        _ => return Err("The connection broke".into()),
                    }
                }
                Ok(())
            };
            if let Err(e) = one.await {
                tries += 1;
                if e == "cancelled" || tries > 5 {
                    return Err(e);
                }
                tokio::time::sleep(std::time::Duration::from_secs(tries)).await;
            }
            continue;
        }
        let (p, want) = (part.clone(), sha.to_string());
        let ok = tokio::task::spawn_blocking(move || hash(&p).is_some_and(|h| h == want)).await.unwrap_or(false);
        if !ok {
            let _ = std::fs::remove_file(&part);
            return Err("The downloaded file is damaged. Please try again".into());
        }
        return std::fs::rename(&part, to).map_err(|e| e.to_string());
    }
}

fn hash(p: &Path) -> Option<String> {
    let mut f = std::fs::File::open(p).ok()?;
    let mut h = Sha256::new();
    let mut buf = vec![0; 4 << 20];
    loop {
        match f.read(&mut buf).ok()? {
            0 => return Some(h.finalize().iter().map(|b| format!("{b:02x}")).collect()),
            n => h.update(&buf[..n]),
        }
    }
}

/// For the Setup and Models screens.
pub fn status(d: &Downloads) -> Value {
    let gb = memory_gb();
    json!(PACKAGES
        .iter()
        .map(|p| {
            let size: u64 = p.files.iter().map(|f| f.size).sum();
            json!({ "id": p.id, "name": p.name, "note": p.note, "size": size, "installed": installed(p.id).is_some(), "downloading": d.running(p.id),
                "planner": p.from_gb > 0, "recommended": p.id == recommended(gb), "fits": p.from_gb <= gb.max(16) })
        })
        .collect::<Vec<_>>())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_mac_gets_a_planner_that_fits() {
        assert_eq!([8, 16, 18, 24, 36, 48, 64, 128].map(recommended), ["qwen3.5-4b", "qwen3.5-4b", "qwen3.5-4b", "qwen3.5-9b", "qwen3.5-9b", "qwen4-35b", "qwen4-35b", "qwen4-35b"]);
        for p in PACKAGES {
            for f in p.files {
                assert!(f.size > 1_000_000 && f.sha256.len() == 64, "{}", f.name);
            }
        }
    }

    /// A tiny server that breaks off the first answer halfway.
    #[tokio::test]
    async fn downloads_resume_and_are_checked() {
        use std::io::{BufRead, BufReader};
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let sha = Sha256::digest(&data).iter().map(|b| format!("{b:02x}")).collect::<String>();
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/f", l.local_addr().unwrap());
        let d = data.clone();
        std::thread::spawn(move || {
            for (i, c) in l.incoming().enumerate() {
                let mut c = c.unwrap();
                let mut from = 0;
                for line in BufReader::new(c.try_clone().unwrap()).lines().map_while(Result::ok) {
                    if let Some(r) = line.to_lowercase().strip_prefix("range: bytes=") {
                        from = r.trim_end_matches('-').parse().unwrap();
                    }
                    if line.is_empty() {
                        break;
                    }
                }
                let rest = &d[from..];
                let _ = write!(c, "HTTP/1.1 206 Partial Content\r\ncontent-length: {}\r\n\r\n", rest.len());
                let _ = c.write_all(if i == 0 { &rest[..rest.len() / 2] } else { rest });
            }
        });
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("m.gguf");
        let http = reqwest::Client::new();
        let stop = AtomicBool::new(false);
        download(&http, &url, &to, data.len() as u64, &sha, &stop, |_| {}).await.unwrap();
        assert_eq!(std::fs::read(&to).unwrap(), data);
        let bad = download(&http, &url, &dir.path().join("n.gguf"), data.len() as u64, &"0".repeat(64), &stop, |_| {}).await;
        assert!(bad.unwrap_err().contains("damaged"));
        assert!(!dir.path().join("n.gguf").exists());
        stop.store(true, Ordering::SeqCst);
        assert_eq!(download(&http, &url, &dir.path().join("o.gguf"), data.len() as u64, &sha, &stop, |_| {}).await.unwrap_err(), "cancelled");
    }
}
