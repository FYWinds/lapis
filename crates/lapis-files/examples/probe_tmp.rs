use std::{collections::BTreeMap, fs, path::PathBuf};
fn main() {
    let mut paths = vec![PathBuf::from(std::env::args_os().nth(1).unwrap())];
    let mut counts: BTreeMap<String, usize> = BTreeMap::new();
    while let Some(path) = paths.pop() {
        if path.is_dir() { paths.extend(fs::read_dir(path).unwrap().map(|e| e.unwrap().path())); continue; }
        let ext = path.extension().unwrap_or_default().to_string_lossy().to_string();
        if !["mp3","flac","m4a","ogg","wav","ncm"].contains(&&*ext) { continue; }
        let info = lapis_files::read(&path).unwrap();
        let head = fs::read(&path).unwrap();
        let k = format!("{ext} {:?} {:?} title={} artists={} dur={} note={} gain={} br0={}", info.format, info.problem, !info.tags.title.is_empty(), !info.tags.artists.is_empty(), info.duration.is_some(), info.note.is_some(), info.gain.is_some(), info.bitrate==0);
        if info.problem == Some(lapis_files::Problem::Damaged) { println!("damaged: size {} head {:02x?} err {:?}", head.len(), &head[..16.min(head.len())], lofty::read_from_path(&path).err().map(|e| format!("{e:?}").chars().take(300).collect::<String>())); }
        *counts.entry(k).or_default() += 1;
    }
    for (k, v) in counts { println!("{v:5} {k}"); }
}
