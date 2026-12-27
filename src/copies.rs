//! Compressed copies of game logs.
//!
//! Hearthstone keeps the logs of its last few sessions only. With a copy, a
//! saved match can still be rehearsed long after. The copies hold the names of
//! other players, as the logs do. They stay in the data folder.
use crate::rehearsal::{self, Game};
use anyhow::{Context, Result};
use flate2::{Compression, write::GzEncoder};
use std::{
    collections::BTreeMap,
    fs::{self, File, TryLockError},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
};

const FOLDER: &str = "games";
/// Which logs were read already.
const SEEN: &str = "seen.json";
/// A file with this name turns the copies off.
const OFF: &str = "copies-off";
pub const KIND: &str = ".log.gz";
/// As many games as the pages show.
pub const MOST: usize = 60;
/// Nobody has written to a finished log for this many seconds.
const REST: u64 = 120;

/// Every session with copies has a folder in here.
pub fn folder(root: &Path) -> PathBuf {
    root.join(FOLDER)
}
pub fn on(root: &Path) -> bool {
    !root.join(OFF).exists()
}
pub fn turn(root: &Path, on: bool) -> std::io::Result<()> {
    if !on {
        fs::write(root.join(OFF), [])
    } else if root.join(OFF).exists() {
        fs::remove_file(root.join(OFF))
    } else {
        Ok(())
    }
}
fn place(root: &Path, session: &str, started: &str) -> Option<PathBuf> {
    let plain = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
            && !s.starts_with('.')
    };
    let name = started.replace(':', "-");
    (plain(session) && plain(&name))
        .then(|| folder(root).join(session).join(format!("{name}{KIND}")))
}
/// The copy of a saved match.
pub fn find(root: &Path, session: &str, started: &str) -> Option<PathBuf> {
    place(root, session, started).filter(|p| p.is_file())
}
/// Every copy, oldest first.
fn all(root: &Path) -> Vec<PathBuf> {
    let list = |d: PathBuf| fs::read_dir(d).into_iter().flatten().flatten();
    let mut out: Vec<_> = list(folder(root))
        .filter(|d| d.path().is_dir())
        .flat_map(|d| list(d.path()))
        .map(|f| f.path())
        .filter(|p| p.to_string_lossy().ends_with(KIND))
        .collect();
    // Both the folders and the files are named after the time.
    out.sort();
    out
}
/// How many copies there are, and their size in bytes.
pub fn amount(root: &Path) -> (usize, u64) {
    let all = all(root);
    let size = |p: &PathBuf| p.metadata().map_or(0, |m| m.len());
    (all.len(), all.iter().map(size).sum())
}
fn drop_copy(path: &Path) -> std::io::Result<()> {
    fs::remove_file(path)?;
    // Only an empty folder goes with it.
    let _ = path.parent().map(fs::remove_dir);
    Ok(())
}
/// Deletes every copy and nothing else.
pub fn clear(root: &Path) -> Result<()> {
    for path in all(root) {
        drop_copy(&path)?;
    }
    // Turned on again, the logs that are left get new copies.
    let seen = folder(root).join(SEEN);
    if seen.exists() {
        fs::remove_file(seen)?;
    }
    Ok(())
}
/// The size of what is in a copy, which its last four bytes tell.
fn inside(path: &Path) -> Option<u32> {
    let mut file = File::open(path).ok()?;
    file.seek(SeekFrom::End(-4)).ok()?;
    let mut size = [0; 4];
    file.read_exact(&mut size).ok()?;
    Some(u32::from_le_bytes(size))
}
/// Returns false when there is a copy already. One of an unfinished game is
/// replaced once the log has more of it.
fn copy(root: &Path, game: &Game) -> Result<bool> {
    let Some(path) = place(root, game.session(), &game.started) else {
        return Ok(false);
    };
    if inside(&path).is_some_and(|n| u64::from(n) >= game.size()) {
        return Ok(false);
    }
    let parent = path.parent().context("Missing folder")?;
    fs::create_dir_all(parent)?;
    // A copy that was cut short never gets the final name.
    let tmp = path.with_extension("tmp");
    let write = || -> Result<()> {
        let mut out = GzEncoder::new(File::create(&tmp)?, Compression::default());
        game.write(&mut out)?;
        out.finish()?.sync_all()?;
        Ok(fs::rename(&tmp, &path)?)
    };
    write().inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
        let _ = fs::remove_dir(parent);
    })?;
    Ok(true)
}
/// Copies every finished game that has no copy yet. Returns how many.
pub fn keep(root: &Path, logs: &Path) -> Result<usize> {
    keep_after(root, logs, REST).context("Could not copy a game log")
}
fn keep_after(root: &Path, logs: &Path, rest: u64) -> Result<usize> {
    if !on(root) || !logs.is_dir() {
        return Ok(0);
    }
    let home = folder(root);
    fs::create_dir_all(&home)?;
    // The tracker and the Control Centre both ask for this.
    let lock = File::create(home.join("copy.lock"))?;
    match lock.try_lock() {
        Ok(()) => {}
        Err(TryLockError::WouldBlock) => return Ok(0),
        Err(TryLockError::Error(e)) => return Err(e.into()),
    }
    let index = home.join(SEEN);
    let old: BTreeMap<String, String> = fs::read(&index)
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default();
    // Logs that are gone drop out of the list.
    let mut seen = BTreeMap::new();
    let mut count = 0;
    let mut sessions: Vec<_> = fs::read_dir(logs)?.flatten().map(|d| d.path()).collect();
    sessions.sort();
    for path in sessions.iter().flat_map(|s| rehearsal::written(s)) {
        let meta = path.metadata()?;
        let modified = meta.modified()?;
        if modified.elapsed().is_ok_and(|t| t.as_secs() < rest) {
            continue;
        }
        let name = path.strip_prefix(logs)?.to_string_lossy().into_owned();
        let stamp = format!("{}-{modified:?}", meta.len());
        if old.get(&name) != Some(&stamp) {
            for game in rehearsal::games(&path)? {
                count += usize::from(copy(root, &game)?);
            }
        }
        seen.insert(name, stamp);
    }
    if seen != old {
        let tmp = home.join("seen.tmp");
        fs::write(&tmp, serde_json::to_vec(&seen)?)?;
        fs::rename(tmp, index)?;
    }
    let all = all(root);
    for path in &all[..all.len().saturating_sub(MOST)] {
        drop_copy(path)?;
    }
    Ok(count)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn game(hour: u32, turns: i32) -> String {
        let mut s = format!(
            "D {hour}:00:00.0000000 GameState.DebugPrintPower() - CREATE_GAME\n\
             D {hour}:00:00.0000000 GameState.DebugPrintGame() - GameType=GT_BATTLEGROUNDS\n"
        );
        for n in 0..turns {
            s += &format!(
                "D {hour}:0{}:00.0000000 GameState.DebugPrintPower() -     TAG_CHANGE Entity=GameEntity tag=TURN value={} \n",
                n + 1,
                2 * n + 1
            );
        }
        s
    }
    fn unpacked(path: &Path) -> String {
        let mut s = String::new();
        flate2::read::GzDecoder::new(File::open(path).unwrap())
            .read_to_string(&mut s)
            .unwrap();
        s
    }
    #[test]
    fn games_outlive_their_logs() {
        let root = std::env::temp_dir().join(format!("mechabob-copies-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let logs = root.join("Logs");
        let session = "Hearthstone_2026_01_02_20_00_00";
        fs::create_dir_all(logs.join(session)).unwrap();
        let log = logs.join(session).join("Power.log");
        let started = ["20:00:00.0000000", "21:00:00.0000000"];
        fs::write(&log, format!("noise\n{}{}", game(20, 3), game(21, 1))).unwrap();
        // Somebody may still be playing.
        assert_eq!(keep(&root, &logs).unwrap(), 0);
        assert_eq!(keep_after(&root, &logs, 0).unwrap(), 2);
        let copy = |i: usize| find(&root, session, started[i]).unwrap();
        // Each copy holds its own game to the byte.
        assert_eq!(unpacked(&copy(0)), game(20, 3));
        assert_eq!(unpacked(&copy(1)), game(21, 1));
        assert_eq!(keep_after(&root, &logs, 0).unwrap(), 0);
        // The second game went on.
        fs::write(&log, format!("noise\n{}{}", game(20, 3), game(21, 4))).unwrap();
        assert_eq!(keep_after(&root, &logs, 0).unwrap(), 1);
        assert_eq!(unpacked(&copy(1)), game(21, 4));

        // Hearthstone cleans up. The rehearsal finds the copy by itself.
        fs::remove_dir_all(logs.join(session)).unwrap();
        assert_eq!(keep_after(&root, &logs, 0).unwrap(), 0);
        let found = rehearsal::find(&copy(0), Some(started[0])).unwrap();
        assert_eq!((found.session(), found.length), (session, 180.));
        let last = rehearsal::find(&folder(&root), None).unwrap();
        assert_eq!(last.started, started[1]);
        assert_eq!(amount(&root).0, 2);

        for odd in ["", "..", "a/b", r"a\b", "../games"] {
            assert!(place(&root, odd, started[0]).is_none(), "{odd}");
            assert!(place(&root, session, odd).is_none(), "{odd}");
        }
        fs::write(folder(&root).join(session).join("mine.txt"), "x").unwrap();
        clear(&root).unwrap();
        assert_eq!(amount(&root), (0, 0));
        assert!(folder(&root).join(session).join("mine.txt").exists());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn copies_can_be_off_and_never_pile_up() {
        let root = std::env::temp_dir().join(format!("mechabob-pile-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let logs = root.join("Logs");
        for n in 0..MOST + 3 {
            let session = logs.join(format!("Hearthstone_2026_01_{n:02}_20_00_00"));
            fs::create_dir_all(&session).unwrap();
            fs::write(session.join("Power_old.log"), game(20, 2)).unwrap();
        }
        turn(&root, false).unwrap();
        assert!(!on(&root));
        assert_eq!(keep_after(&root, &logs, 0).unwrap(), 0);
        turn(&root, true).unwrap();
        keep_after(&root, &logs, 0).unwrap();
        assert_eq!(amount(&root).0, MOST);
        let (old, new) = (2, 3);
        let at = |n| {
            find(
                &root,
                &format!("Hearthstone_2026_01_{n:02}_20_00_00"),
                "20:00:00.0000000",
            )
        };
        assert!(at(old).is_none() && at(new).is_some());
        // The oldest do not come back while their logs still exist.
        assert_eq!(keep_after(&root, &logs, 0).unwrap(), 0);
        fs::remove_dir_all(root).unwrap();
    }
}
