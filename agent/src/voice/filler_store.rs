use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs::{self, File};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{SystemTime, UNIX_EPOCH};

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};

use super::fillers::{Bag, Filler, FillerSet, Random};
use crate::storage;

const DIRECTORY: &str = "/data/wallview/voice-fillers";
const INCOMING: &str = ".incoming";
const MANIFEST: &str = "manifest.json";
const RECENT: &str = "recent";
const PROTOCOL: u32 = 2;
const KEY_LENGTH: usize = 16;
const MAX_FILES: usize = 24;
const MIN_FILE_BYTES: usize = 6_400;
const MAX_FILE_BYTES: usize = 48_000;
const MAX_SET_BYTES: usize = 768 * 1024;
const MIN_FILES: usize = 2;
const MAX_TEXT: usize = 40;
const MAX_LANGUAGE: usize = 16;
const QUEUED_JOBS: usize = 4;
const KEPT_PREVIOUS: usize = 2;
const MIN_FREE_BYTES: u64 = 4 * 1024 * 1024;

pub type Reply = Box<dyn FnOnce(Result<Vec<u8>, String>) + Send>;

pub struct Put {
    key: String,
    index: usize,
    count: usize,
    text: String,
    audio: Vec<u8>,
}

pub struct Commit {
    key: String,
    count: usize,
    language: String,
}

pub struct Pick {
    pub key: String,
    pub text: String,
    pub samples: Arc<[i16]>,
}

struct Manifest {
    key: String,
    language: String,
    files: Vec<Entry>,
}

#[derive(Clone)]
struct Entry {
    name: String,
    text: String,
    samples: usize,
    sha256: String,
}

impl Manifest {
    fn json(&self) -> Value {
        let files: Vec<Value> = self
            .files
            .iter()
            .map(|entry| json!({"name": entry.name, "text": entry.text, "samples": entry.samples, "sha256": entry.sha256}))
            .collect();
        json!({"protocol": PROTOCOL, "key": self.key, "language": self.language, "files": files})
    }

    fn from_json(value: &Value) -> Option<Manifest> {
        let text = |value: &Value, name: &str| value.get(name)?.as_str().map(str::to_string);
        if value.get("protocol")?.as_u64()? != u64::from(PROTOCOL) {
            return None;
        }
        let entry = |file: &Value| {
            Some(Entry {
                name: text(file, "name")?,
                text: text(file, "text")?,
                samples: usize::try_from(file.get("samples")?.as_u64()?).ok()?,
                sha256: text(file, "sha256")?,
            })
        };
        Some(Manifest {
            key: text(value, "key")?,
            language: text(value, "language")?,
            files: value.get("files")?.as_array()?.iter().map(entry).collect::<Option<_>>()?,
        })
    }
}

#[derive(Default, PartialEq, Eq)]
pub struct Keys {
    pub link: u64,
    pub key: String,
    pub key_2: String,
    pub wake_word: String,
    pub wake_word_2: String,
}

impl Keys {
    fn of(&self, phrase: &str) -> Option<&str> {
        if phrase.is_empty() || phrase == self.wake_word {
            Some(&self.key)
        } else if phrase == self.wake_word_2 {
            Some(&self.key_2)
        } else {
            None
        }
    }
}

struct State {
    chosen: Option<Keys>,
    set: Option<Arc<FillerSet>>,
    bag: Bag,
    random: Random,
    noticed: bool,
}

pub fn valid_key(key: &str) -> bool {
    key.len() == KEY_LENGTH && key.bytes().all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

pub fn parse_put(key: &str, index: i32, count: i32, text: &str, audio: &str) -> Result<Put, String> {
    if !valid_key(key) {
        return Err("the key is not 16 hexadecimal digits".into());
    }
    let count = usize::try_from(count).ok().filter(|count| (1..=MAX_FILES).contains(count)).ok_or_else(|| format!("the count is not 1 to {MAX_FILES}"))?;
    let index = usize::try_from(index).ok().filter(|index| *index < count).ok_or("the index is not below the count")?;
    if !(1..=MAX_TEXT).contains(&text.chars().count()) || text.chars().any(char::is_control) {
        return Err(format!("the text is not 1 to {MAX_TEXT} characters"));
    }
    let wrong_length = || format!("the audio is not {MIN_FILE_BYTES} to {MAX_FILE_BYTES} bytes of 16-bit samples");
    if audio.len() > MAX_FILE_BYTES.div_ceil(3) * 4 {
        return Err(wrong_length());
    }
    let audio = STANDARD.decode(audio).map_err(|_| "the audio is not base64")?;
    if !(MIN_FILE_BYTES..=MAX_FILE_BYTES).contains(&audio.len()) || !audio.len().is_multiple_of(2) {
        return Err(wrong_length());
    }
    Ok(Put { key: key.into(), index, count, text: text.into(), audio })
}

pub fn parse_commit(key: &str, count: i32, language: &str) -> Result<Commit, String> {
    if !valid_key(key) {
        return Err("the key is not 16 hexadecimal digits".into());
    }
    let count = usize::try_from(count).ok().filter(|count| (1..=MAX_FILES).contains(count)).ok_or_else(|| format!("the count is not 1 to {MAX_FILES}"))?;
    if language.len() > MAX_LANGUAGE || !language.bytes().all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') {
        return Err(format!("the language is not at most {MAX_LANGUAGE} letters, digits or hyphens"));
    }
    Ok(Commit { key: key.into(), count, language: language.into() })
}

fn file_name(index: usize) -> String {
    format!("{:02}.raw", index + 1)
}

fn digest(data: &[u8]) -> String {
    Sha256::digest(data).iter().map(|byte| format!("{byte:02x}")).collect()
}

fn samples(data: &[u8]) -> Arc<[i16]> {
    data.as_chunks::<2>().0.iter().map(|&pair| i16::from_le_bytes(pair)).collect()
}

fn remove_directory(path: &Path) {
    match fs::remove_dir_all(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => crate::log_warning!("voice: cannot remove {}: {error}", path.display()),
        _ => {}
    }
}

fn sync(path: &Path) -> io::Result<()> {
    File::open(path)?.sync_all()
}

fn free_bytes(path: &Path) -> io::Result<u64> {
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut status = unsafe { std::mem::zeroed::<libc::statvfs>() };
    if unsafe { libc::statvfs(path.as_ptr(), &mut status) } != 0 {
        return Err(io::Error::last_os_error());
    }
    #[allow(clippy::unnecessary_cast)]
    Ok(status.f_bavail as u64 * status.f_frsize as u64)
}

fn read_set(directory: &Path, key: &str) -> Result<FillerSet, String> {
    let text = fs::read_to_string(directory.join(MANIFEST)).map_err(|error| error.to_string())?;
    let value: Value = serde_json::from_str(&text).map_err(|error| error.to_string())?;
    let manifest = Manifest::from_json(&value).ok_or("the manifest is not readable")?;
    if manifest.key != key || manifest.files.len() > MAX_FILES {
        return Err("the manifest does not match".into());
    }
    let mut total = 0;
    let mut files = Vec::new();
    for (index, entry) in manifest.files.into_iter().enumerate() {
        if entry.name != file_name(index) {
            return Err("the manifest names another file".into());
        }
        let data = fs::read(directory.join(&entry.name)).map_err(|error| format!("{}: {error}", entry.name))?;
        total += data.len();
        if data.len() != entry.samples.saturating_mul(2) || !(MIN_FILE_BYTES..=MAX_FILE_BYTES).contains(&data.len()) || digest(&data) != entry.sha256 {
            return Err(format!("{} is not the stored audio", entry.name));
        }
        files.push(Filler { text: entry.text, samples: samples(&data) });
    }
    if total > MAX_SET_BYTES || files.len() < MIN_FILES {
        return Err("the set is not complete".into());
    }
    Ok(FillerSet { key: key.into(), files })
}

struct Incoming {
    key: String,
    count: usize,
    files: BTreeMap<usize, (Entry, usize)>,
}

struct Store {
    directory: PathBuf,
    state: Arc<Mutex<State>>,
    incoming: Option<Incoming>,
    free: fn(&Path) -> io::Result<u64>,
}

impl Store {
    fn new(directory: PathBuf, state: Arc<Mutex<State>>, free: fn(&Path) -> io::Result<u64>) -> Store {
        let store = Store { directory, state, incoming: None, free };
        remove_directory(&store.directory.join(INCOMING));
        store
    }

    fn discard(&mut self) {
        self.incoming = None;
        remove_directory(&self.directory.join(INCOMING));
    }

    fn put(&mut self, put: Result<Put, String>) -> Result<Vec<u8>, String> {
        let stored = put.and_then(|put| self.store(put));
        if stored.is_err() {
            self.discard();
        }
        stored.map(|()| Vec::new())
    }

    fn store(&mut self, put: Put) -> Result<(), String> {
        let directory = self.directory.join(INCOMING);
        if put.index == 0 || self.incoming.as_ref().is_none_or(|incoming| incoming.key != put.key || incoming.count != put.count) {
            self.discard();
            fs::create_dir_all(&directory).map_err(|error| format!("cannot create the incoming set: {error}"))?;
        }
        let incoming = self.incoming.get_or_insert_with(|| Incoming { key: put.key.clone(), count: put.count, files: BTreeMap::new() });
        let others: usize = incoming.files.iter().filter(|(index, _)| **index != put.index).map(|(_, (_, bytes))| bytes).sum();
        if others + put.audio.len() > MAX_SET_BYTES {
            return Err(format!("the set is over {MAX_SET_BYTES} bytes"));
        }
        let name = file_name(put.index);
        fs::write(directory.join(&name), &put.audio).map_err(|error| format!("cannot store the file: {error}"))?;
        let entry = Entry { name, text: put.text, samples: put.audio.len() / 2, sha256: digest(&put.audio) };
        incoming.files.insert(put.index, (entry, put.audio.len()));
        Ok(())
    }

    fn commit(&mut self, commit: Result<Commit, String>) -> Result<Vec<u8>, String> {
        let committed = commit.and_then(|commit| self.complete(commit));
        if committed.is_err() {
            self.discard();
        }
        committed.map(|()| Vec::new())
    }

    fn complete(&mut self, commit: Commit) -> Result<(), String> {
        let Some(incoming) = &self.incoming else {
            return Err("no files were put".into());
        };
        if incoming.key != commit.key || incoming.count != commit.count {
            return Err("the key or the count differs from the files".into());
        }
        if incoming.files.len() != incoming.count {
            return Err("files are missing".into());
        }
        if incoming.count < MIN_FILES {
            return Err(format!("fewer than {MIN_FILES} files"));
        }
        let free = (self.free)(&self.directory).map_err(|error| format!("cannot read the free space: {error}"))?;
        if free < MIN_FREE_BYTES {
            return Err("too little free space".into());
        }
        let manifest = Manifest {
            key: commit.key.clone(),
            language: commit.language,
            files: incoming.files.values().map(|(entry, _)| entry.clone()).collect(),
        };
        let count = manifest.files.len();
        self.publish(&manifest).map_err(|error| format!("cannot store the set: {error}"))?;
        self.incoming = None;
        crate::log_info!("voice: stored {count} filler words as set {}", commit.key);
        self.touch(&commit.key);
        self.forget(&commit.key);
        self.load(&commit.key);
        self.prune();
        Ok(())
    }

    fn publish(&self, manifest: &Manifest) -> io::Result<()> {
        let incoming = self.directory.join(INCOMING);
        for entry in &manifest.files {
            sync(&incoming.join(&entry.name))?;
        }
        storage::write_durably(incoming.join(MANIFEST), manifest.json().to_string().as_bytes())?;
        let target = self.directory.join(&manifest.key);
        remove_directory(&target);
        fs::rename(&incoming, &target)?;
        sync(&self.directory)
    }

    fn current_key(&self) -> String {
        self.state.lock().unwrap().chosen.as_ref().map(|keys| keys.key.clone()).unwrap_or_default()
    }

    fn forget(&self, key: &str) {
        let mut state = self.state.lock().unwrap();
        state.set = state.set.take().filter(|set| set.key != key);
    }

    fn loaded(&self, key: &str) -> bool {
        self.state.lock().unwrap().set.as_ref().is_some_and(|set| set.key == key)
    }

    fn load(&mut self, key: &str) {
        if key.is_empty() || key != self.current_key() || self.loaded(key) {
            return;
        }
        let directory = self.directory.join(key);
        if !directory.is_dir() {
            return;
        }
        match read_set(&directory, key) {
            Ok(set) => {
                let mut state = self.state.lock().unwrap();
                state.set = Some(Arc::new(set));
                state.bag = Bag::default();
            }
            Err(error) => {
                crate::log_warning!("voice: removing the unusable filler set {key}: {error}");
                remove_directory(&directory);
            }
        }
    }

    fn directories(&self) -> Vec<String> {
        let mut directories: Vec<String> = fs::read_dir(&self.directory)
            .into_iter()
            .flatten()
            .filter_map(Result::ok)
            .filter_map(|entry| entry.file_name().into_string().ok())
            .filter(|name| valid_key(name))
            .collect();
        directories.sort();
        directories
    }

    fn held(&self) -> Vec<String> {
        self.directories().into_iter().filter(|key| self.directory.join(key).join(MANIFEST).is_file()).collect()
    }

    fn recent(&self) -> Vec<String> {
        fs::read_to_string(self.directory.join(RECENT)).unwrap_or_default().lines().filter(|line| valid_key(line)).map(str::to_string).collect()
    }

    fn touch(&self, key: &str) {
        let mut recent = self.recent();
        if recent.first().is_some_and(|first| first == key) || !self.directory.join(key).is_dir() {
            return;
        }
        recent.retain(|known| known != key);
        recent.insert(0, key.to_string());
        recent.truncate(MAX_FILES);
        if let Err(error) = storage::write_durably(self.directory.join(RECENT), recent.join("\n").as_bytes()) {
            crate::log_warning!("voice: cannot store the order of the filler sets: {error}");
        }
    }

    fn prune(&self) {
        let current = self.current_key();
        let held = self.held();
        let mut order = self.recent();
        order.extend(held.iter().cloned());
        let mut kept: Vec<&String> = Vec::new();
        for key in &order {
            if *key != current && held.contains(key) && !kept.contains(&key) && kept.len() < KEPT_PREVIOUS {
                kept.push(key);
            }
        }
        for key in self.directories().iter().filter(|key| !held.contains(key) || (**key != current && !kept.contains(key))) {
            remove_directory(&self.directory.join(key));
        }
    }

    fn answer_use(&mut self) -> Result<Vec<u8>, String> {
        let current = self.current_key();
        self.load(&current);
        let active = if self.loaded(&current) { current } else { String::new() };
        if !active.is_empty() {
            self.touch(&active);
        }
        let answer = json!({
            "protocol": PROTOCOL,
            "held": self.held(),
            "active": active,
            "max_files": MAX_FILES,
            "min_file_bytes": MIN_FILE_BYTES,
            "max_file_bytes": MAX_FILE_BYTES,
            "max_set_bytes": MAX_SET_BYTES,
        });
        Ok(answer.to_string().into_bytes())
    }

    fn work(&mut self, job: Job) {
        match job {
            Job::Use(reply) => reply(self.answer_use()),
            Job::Put(put, reply) => reply(self.put(put)),
            Job::Commit(commit, reply) => reply(self.commit(commit)),
        }
    }
}

enum Job {
    Use(Reply),
    Put(Result<Put, String>, Reply),
    Commit(Result<Commit, String>, Reply),
}

fn serve(directory: PathBuf, state: Arc<Mutex<State>>, jobs: Receiver<Job>) {
    storage::wait_until_ready("voice: the filler word store");
    if let Err(error) = fs::create_dir_all(&directory) {
        crate::log_warning!("voice: cannot create {}: {error}", directory.display());
    }
    let mut store = Store::new(directory, state, free_bytes);
    for job in jobs {
        store.work(job);
    }
}

#[derive(Clone)]
pub struct Fillers {
    state: Arc<Mutex<State>>,
    jobs: SyncSender<Job>,
    waiting: Arc<Mutex<Option<Receiver<Job>>>>,
}

impl Default for Fillers {
    fn default() -> Self {
        let seed = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |elapsed| elapsed.as_nanos() as u64);
        let (jobs, received) = mpsc::sync_channel(QUEUED_JOBS);
        let state = State { chosen: None, set: None, bag: Bag::default(), random: Random::new(seed), noticed: false };
        Fillers { state: Arc::new(Mutex::new(state)), jobs, waiting: Arc::new(Mutex::new(Some(received))) }
    }
}

impl Fillers {
    pub fn start(&self) {
        let Some(jobs) = self.waiting.lock().unwrap().take() else {
            return;
        };
        let state = self.state.clone();
        let spawned = thread::Builder::new().name("voice-fillers".into()).spawn(move || serve(PathBuf::from(DIRECTORY), state, jobs));
        if let Err(error) = spawned {
            crate::log_warning!("voice: cannot start the filler word store: {error}");
        }
    }

    fn send(&self, job: Job) {
        let (job, reason) = match self.jobs.try_send(job) {
            Ok(()) => return,
            Err(TrySendError::Full(job)) => (job, "the filler word store is busy"),
            Err(TrySendError::Disconnected(job)) => (job, "the filler word store is not running"),
        };
        let (Job::Use(reply) | Job::Put(_, reply) | Job::Commit(_, reply)) = job;
        reply(Err(reason.into()));
    }

    pub fn use_keys(&self, keys: Keys, reply: Reply) {
        if ![&keys.key, &keys.key_2].into_iter().all(|key| key.is_empty() || valid_key(key)) {
            return reply(Err("a key is not 16 hexadecimal digits".into()));
        }
        let mut state = self.state.lock().unwrap();
        if state.chosen.as_ref() != Some(&keys) {
            state.noticed = false;
            state.chosen = Some(keys);
        }
        drop(state);
        self.send(Job::Use(reply));
    }

    pub fn put(&self, put: Result<Put, String>, reply: Reply) {
        self.send(Job::Put(put, reply));
    }

    pub fn commit(&self, commit: Result<Commit, String>, reply: Reply) {
        self.send(Job::Commit(commit, reply));
    }

    pub fn closed(&self, link: u64) {
        let mut state = self.state.lock().unwrap();
        if state.chosen.as_ref().is_some_and(|keys| keys.link == link) {
            state.chosen = None;
        }
    }

    pub fn pick(&self, wake_phrase: &str) -> Option<Pick> {
        let mut state = self.state.lock().unwrap();
        let State { chosen, set, bag, random, noticed } = &mut *state;
        let keys = chosen.as_ref()?;
        let Some(set) = set.as_ref().filter(|set| keys.of(wake_phrase) == Some(set.key.as_str())) else {
            if !std::mem::replace(noticed, true) {
                crate::log_notice!("voice: no filler set for the current voice");
            }
            return None;
        };
        let file = &set.files[bag.draw(set, random)?];
        Some(Pick { key: set.key.clone(), text: file.text.clone(), samples: file.samples.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const KEY: &str = "0123456789abcdef";
    const OTHER: &str = "1111111111111111";

    fn plenty(_: &Path) -> io::Result<u64> {
        Ok(u64::MAX)
    }

    struct Fixture {
        directory: PathBuf,
        fillers: Fillers,
        jobs: Receiver<Job>,
        store: Store,
    }

    impl Fixture {
        fn new(name: &str) -> Fixture {
            let directory = std::env::temp_dir().join(format!("wallview-fillers-{}-{name}", std::process::id()));
            remove_directory(&directory);
            fs::create_dir_all(&directory).unwrap();
            let fillers = Fillers::default();
            let jobs = fillers.waiting.lock().unwrap().take().unwrap();
            let store = Store::new(directory.clone(), fillers.state.clone(), plenty);
            Fixture { directory, fillers, jobs, store }
        }

        fn use_keys(&mut self, link: u64, key: &str, key_2: &str) -> Value {
            let (answered, answer) = mpsc::channel();
            let keys = Keys { link, key: key.into(), key_2: key_2.into(), wake_word: "Okay Nabu".into(), wake_word_2: "Hey Jarvis".into() };
            self.fillers.use_keys(keys, Box::new(move |result| answered.send(result).unwrap()));
            self.store.work(self.jobs.try_recv().unwrap());
            serde_json::from_slice(&answer.try_recv().unwrap().unwrap()).unwrap()
        }

        fn put(&mut self, key: &str, index: i32, count: i32, bytes: usize) -> Result<Vec<u8>, String> {
            let audio = STANDARD.encode(vec![index as u8; bytes]);
            self.store.put(parse_put(key, index, count, &format!("Phrase {index}."), &audio))
        }

        fn commit(&mut self, key: &str, count: i32) -> Result<Vec<u8>, String> {
            self.store.commit(parse_commit(key, count, "en"))
        }

        fn set(&mut self, key: &str) {
            for index in 0..4 {
                self.put(key, index, 4, MIN_FILE_BYTES).unwrap();
            }
            self.commit(key, 4).unwrap();
        }

        fn held(&self) -> Vec<String> {
            self.store.held()
        }

        fn incoming(&self) -> bool {
            self.directory.join(INCOMING).exists()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            remove_directory(&self.directory);
        }
    }

    #[test]
    fn a_pushed_set_is_stored_loaded_and_reported() {
        let mut fixture = Fixture::new("stored");
        let answer = fixture.use_keys(1, KEY, KEY);
        assert_eq!(answer, json!({"protocol": 2, "held": [], "active": "", "max_files": 24, "min_file_bytes": 6400, "max_file_bytes": 48000, "max_set_bytes": 786432}));
        assert!(fixture.fillers.pick("").is_none());
        fixture.set(KEY);
        assert!(!fixture.incoming());
        let manifest = Manifest::from_json(&serde_json::from_str(&fs::read_to_string(fixture.directory.join(KEY).join(MANIFEST)).unwrap()).unwrap()).unwrap();
        assert_eq!(manifest.files.iter().map(|entry| (entry.name.as_str(), entry.samples)).collect::<Vec<_>>(), [("01.raw", 3200), ("02.raw", 3200), ("03.raw", 3200), ("04.raw", 3200)]);
        assert_eq!(manifest.files[1].sha256, digest(&[1; MIN_FILE_BYTES]));
        let answer = fixture.use_keys(2, KEY, "");
        assert_eq!((&answer["held"], &answer["active"]), (&json!([KEY]), &json!(KEY)));
        let pick = fixture.fillers.pick("").unwrap();
        assert_eq!((pick.key.as_str(), pick.samples.len()), (KEY, 3200));
    }

    #[test]
    fn nothing_is_picked_for_another_key_or_after_the_connection_closed() {
        let mut fixture = Fixture::new("current");
        fixture.use_keys(1, KEY, OTHER);
        fixture.set(KEY);
        assert!(fixture.fillers.pick("").is_some());
        assert!(fixture.fillers.pick("Okay Nabu").is_some());
        assert!(fixture.fillers.pick("Hey Jarvis").is_none(), "the second wake word has another voice");
        assert!(fixture.fillers.pick("Alexa").is_none(), "a phrase Home Assistant has no select for");
        fixture.fillers.closed(2);
        assert!(fixture.fillers.pick("").is_some());
        fixture.fillers.closed(1);
        assert!(fixture.fillers.pick("").is_none());
        fixture.use_keys(3, OTHER, OTHER);
        assert!(fixture.fillers.pick("").is_none());
        fixture.use_keys(3, "", "");
        assert!(fixture.fillers.pick("").is_none());
    }

    #[test]
    fn a_wake_phrase_takes_the_key_of_the_select_that_names_it() {
        let keys = Keys { key: KEY.into(), key_2: OTHER.into(), wake_word_2: "Hey Jarvis".into(), ..Keys::default() };
        assert_eq!(keys.of("Hey Jarvis"), Some(OTHER), "the first select is unset");
        assert_eq!(keys.of(""), Some(KEY), "the Listen button");
        assert_eq!(keys.of("Okay Nabu"), None);
        let both = Keys { wake_word: "Hey Jarvis".into(), ..keys };
        assert_eq!(both.of("Hey Jarvis"), Some(KEY));
    }

    #[test]
    fn a_new_push_replaces_one_that_was_interrupted() {
        let mut fixture = Fixture::new("interrupted");
        for (index, count) in [(0, 5), (1, 5), (2, 5), (3, 5), (1, 4), (0, 4)] {
            fixture.put(KEY, index, count, MIN_FILE_BYTES).unwrap();
        }
        assert_eq!(fixture.commit(KEY, 4).unwrap_err(), "files are missing");
        for (index, count) in [(0, 4), (1, 4), (2, 4), (0, 4)] {
            fixture.put(KEY, index, count, MIN_FILE_BYTES).unwrap();
        }
        assert_eq!(fixture.commit(KEY, 4).unwrap_err(), "files are missing");
        for (index, count) in [(0, 5), (1, 4), (0, 4), (1, 4), (2, 4), (3, 4)] {
            fixture.put(KEY, index, count, MIN_FILE_BYTES).unwrap();
        }
        fixture.commit(KEY, 4).unwrap();
        assert_eq!(fixture.held(), [KEY]);
    }

    #[test]
    fn a_call_over_the_queue_is_refused() {
        let fillers = Fillers::default();
        let (answered, answer) = mpsc::channel();
        for _ in 0..=QUEUED_JOBS {
            let answered = answered.clone();
            fillers.put(Err("never worked".into()), Box::new(move |result| answered.send(result).unwrap()));
        }
        assert_eq!(answer.try_recv().unwrap().unwrap_err(), "the filler word store is busy");
        assert!(answer.try_recv().is_err());
    }

    #[test]
    fn a_refused_file_discards_the_incoming_set() {
        let mut fixture = Fixture::new("refused");
        let good = STANDARD.encode([0u8; MIN_FILE_BYTES]);
        let long_text = "a".repeat(MAX_TEXT + 1);
        let refused = [
            parse_put("0123456789ABCDEF", 0, 3, "a", &good),
            parse_put("0123", 0, 3, "a", &good),
            parse_put(KEY, 3, 3, "a", &good),
            parse_put(KEY, -1, 3, "a", &good),
            parse_put(KEY, 0, 25, "a", &good),
            parse_put(KEY, 0, 3, "", &good),
            parse_put(KEY, 0, 3, &long_text, &good),
            parse_put(KEY, 0, 3, "a\nb", &good),
            parse_put(KEY, 0, 3, "a", "not base64!"),
            parse_put(KEY, 0, 3, "a", &STANDARD.encode([0u8; MIN_FILE_BYTES + 1])),
            parse_put(KEY, 0, 3, "a", &STANDARD.encode([0u8; MIN_FILE_BYTES - 2])),
            parse_put(KEY, 0, 3, "a", &STANDARD.encode([0u8; MAX_FILE_BYTES + 2])),
        ];
        for (number, put) in refused.into_iter().enumerate() {
            fixture.put(KEY, 0, 3, MIN_FILE_BYTES).unwrap();
            assert!(fixture.store.put(put).is_err(), "{number}");
            assert!(!fixture.incoming() && fixture.store.incoming.is_none(), "{number}");
        }
        for index in 0..16 {
            fixture.put(KEY, index, 24, MAX_FILE_BYTES).unwrap();
        }
        fixture.put(KEY, 15, 24, MAX_FILE_BYTES).unwrap();
        assert!(fixture.put(KEY, 16, 24, MAX_FILE_BYTES).is_err());
        assert!(!fixture.incoming());
    }

    #[test]
    fn a_file_holds_up_to_one_and_a_half_seconds() {
        let put = |bytes: usize| parse_put(KEY, 0, 4, "a", &STANDARD.encode(vec![0u8; bytes]));
        assert!(put(48_000).is_ok());
        assert!(put(48_002).is_err());
    }

    #[test]
    fn an_incomplete_set_is_not_committed() {
        let mut fixture = Fixture::new("incomplete");
        assert!(fixture.commit(KEY, 4).is_err());
        for index in 0..3 {
            fixture.put(KEY, index, 4, MIN_FILE_BYTES).unwrap();
        }
        assert_eq!(fixture.commit(KEY, 4).unwrap_err(), "files are missing");
        fixture.put(KEY, 0, 1, MIN_FILE_BYTES).unwrap();
        assert_eq!(fixture.commit(KEY, 1).unwrap_err(), "fewer than 2 files");
        fixture.put(KEY, 0, 1, MIN_FILE_BYTES).unwrap();
        assert!(fixture.commit(OTHER, 1).is_err());
        fixture.store.free = |_| Ok(MIN_FREE_BYTES - 1);
        for index in 0..4 {
            fixture.put(KEY, index, 4, MIN_FILE_BYTES).unwrap();
        }
        assert_eq!(fixture.commit(KEY, 4).unwrap_err(), "too little free space");
        assert!(parse_commit(KEY, 4, "zh-Hant-TW").is_ok());
        for language in ["a".repeat(MAX_LANGUAGE + 1), "en_US".into(), "čeština".into()] {
            assert!(parse_commit(KEY, 4, &language).is_err(), "{language}");
        }
        assert!(fixture.held().is_empty() && !fixture.incoming());
    }

    #[test]
    fn a_stored_manifest_has_no_pools_or_rule() {
        let mut fixture = Fixture::new("plain");
        fixture.set(KEY);
        let manifest: Value = serde_json::from_str(&fs::read_to_string(fixture.directory.join(KEY).join(MANIFEST)).unwrap()).unwrap();
        assert_eq!(manifest["protocol"], 2);
        assert!(manifest.get("rule").is_none());
        assert!(manifest["files"].as_array().unwrap().iter().all(|file| file.get("pool").is_none()));
    }

    #[test]
    fn a_protocol_1_set_is_removed_when_it_is_loaded() {
        let mut fixture = Fixture::new("earlier");
        fixture.set(KEY);
        let path = fixture.directory.join(KEY).join(MANIFEST);
        let mut manifest: Value = serde_json::from_str(&fs::read_to_string(&path).unwrap()).unwrap();
        manifest["protocol"] = json!(1);
        fs::write(&path, manifest.to_string()).unwrap();
        let answer = fixture.use_keys(1, KEY, KEY);
        assert_eq!((&answer["held"], &answer["active"]), (&json!([]), &json!("")));
        assert!(!fixture.directory.join(KEY).exists());
    }

    #[test]
    fn a_torn_set_is_removed_when_it_is_loaded() {
        let mut fixture = Fixture::new("torn");
        for damage in [vec![0; MIN_FILE_BYTES - 2], vec![9; MIN_FILE_BYTES]] {
            fixture.set(KEY);
            fs::write(fixture.directory.join(KEY).join("02.raw"), damage).unwrap();
            let answer = fixture.use_keys(1, KEY, KEY);
            assert_eq!((&answer["held"], &answer["active"]), (&json!([]), &json!("")));
            assert!(!fixture.directory.join(KEY).exists());
            fixture.use_keys(1, "", "");
        }
    }

    #[test]
    fn the_current_set_and_the_two_used_last_are_kept() {
        let mut fixture = Fixture::new("pruned");
        let keys = ["aaaaaaaaaaaaaaaa", "bbbbbbbbbbbbbbbb", "cccccccccccccccc", "dddddddddddddddd", "eeeeeeeeeeeeeeee"];
        for key in &keys[..3] {
            fixture.use_keys(1, key, "");
            fixture.set(key);
        }
        fixture.use_keys(1, keys[0], "");
        fixture.set(keys[3]);
        assert_eq!(fixture.held(), [keys[0], keys[2], keys[3]], "the current set, the new one and the one used before it");
        fixture.use_keys(1, keys[2], "");
        fixture.set(keys[4]);
        assert_eq!(fixture.held(), [keys[2], keys[3], keys[4]]);
    }

    #[test]
    fn a_set_without_a_manifest_is_pruned() {
        let mut fixture = Fixture::new("unlisted");
        fs::create_dir_all(fixture.directory.join(OTHER)).unwrap();
        fs::write(fixture.directory.join(OTHER).join("01.raw"), [0; 2]).unwrap();
        fixture.set(KEY);
        assert!(!fixture.directory.join(OTHER).exists() && fixture.directory.join(KEY).exists());
    }

    #[test]
    fn a_set_left_incoming_is_removed_at_start() {
        let fixture = Fixture::new("leftover");
        fs::create_dir_all(fixture.directory.join(INCOMING)).unwrap();
        fs::write(fixture.directory.join(INCOMING).join("01.raw"), [0; 2]).unwrap();
        Store::new(fixture.directory.clone(), fixture.fillers.state.clone(), plenty);
        assert!(!fixture.incoming());
    }
}
