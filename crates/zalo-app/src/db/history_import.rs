//! Offline import of user-selected, already readable transcripts and local files.
//! No session or source database is opened. Nothing here emits live events.
use crate::{core::SessionGuard, media::media_file_key, AppCore};
use rusqlite::params;
use serde::Deserialize;
use serde_json::Value;
use std::{
    collections::HashMap,
    fs::File,
    io::{BufRead, BufReader, Read},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Row {
    #[serde(default, alias = "ownId")]
    owner_uid: Option<String>,
    thread_id: String,
    #[serde(default)]
    thread_name: String,
    msg_id: String,
    cli_msg_id: Option<String>,
    sender_id: String,
    #[serde(default)]
    sender_name: String,
    timestamp: i64,
    #[serde(rename = "type")]
    kind: Value,
    #[serde(default)]
    text: Option<String>,
    attachment: Option<Value>,
    #[serde(default)]
    recalled: bool,
    #[serde(default)]
    deleted: bool,
}

fn numeric(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s != "0" && s.bytes().all(|b| b.is_ascii_digit())
}

impl Row {
    fn thread(&self) -> (&str, &str) {
        if let Some(id) = self.thread_id.strip_prefix('g') {
            (id, "group")
        } else {
            (
                self.thread_id.strip_prefix('u').unwrap_or(&self.thread_id),
                "user",
            )
        }
    }
    fn supported(&self) -> bool {
        numeric(self.thread().0)
            && numeric(&self.msg_id)
            && numeric(&self.sender_id)
            && self
                .cli_msg_id
                .as_deref()
                .is_none_or(|c| c.is_empty() || c == "0" || numeric(c))
            && (1_000_000_000_000..10_000_000_000_000).contains(&self.timestamp)
            && !self.recalled
            && !self.deleted
            && self.attachment.is_none()
            && (self.kind == 1 || self.kind == "webchat")
            && self.text.as_deref().is_some_and(|t| !t.trim().is_empty())
    }
}

struct Attachment {
    tid: String,
    mid: String,
    key: String,
    name: String,
    size: u64,
    checksum: String,
    path: PathBuf,
}
pub struct Preview {
    guard: SessionGuard,
    rows: Vec<Row>,
    files: Vec<Attachment>,
    pub skipped: usize,
    bytes: usize,
}
impl Preview {
    pub fn new(core: &AppCore, owner: &str) -> Result<Self, String> {
        let guard = core.session_guard();
        if core
            .db
            .current_path
            .lock()
            .map_err(|_| "Profile unavailable")?
            .is_none()
        {
            return Err("Unlock the local database before importing".into());
        }
        if guard.uid != owner || !core.db.matches_owner(owner) {
            return Err("Account changed".into());
        }
        Ok(Self {
            guard,
            rows: Vec::new(),
            files: Vec::new(),
            skipped: 0,
            bytes: 0,
        })
    }
    pub fn messages(&self) -> usize {
        self.rows.len()
    }
    pub fn attachments(&self) -> usize {
        self.files.len()
    }
    pub fn chats(&self) -> usize {
        self.rows
            .iter()
            .map(|m| m.thread().0)
            .chain(self.files.iter().map(|f| f.tid.as_str()))
            .collect::<std::collections::HashSet<_>>()
            .len()
    }
    fn check(&self, core: &AppCore, cancel: &AtomicBool) -> Result<(), String> {
        if cancel.load(Ordering::Acquire) {
            return Err("Đã huỷ / Cancelled".into());
        }
        if !core.check_session_guard(&self.guard) {
            return Err("Account changed".into());
        }
        Ok(())
    }
    /// Group messages are shared across members. Only direct messages can
    /// use outgoing overlap as a fallback for a missing owner field.
    pub fn transcript(
        &mut self,
        core: &AppCore,
        reader: impl Read,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let mut input = BufReader::new(reader);
        let mut line = Vec::new();
        let mut thread = None;
        let mut outgoing_overlap = false;
        let mut rows = Vec::new();
        loop {
            self.check(core, cancel)?;
            line.clear();
            let n = (&mut input)
                .take(1024 * 1024 + 1)
                .read_until(b'\n', &mut line)
                .map_err(|e| e.to_string())?;
            if n == 0 {
                break;
            }
            self.bytes += n;
            if n > 1024 * 1024
                || self.bytes > 64 * 1024 * 1024
                || self.rows.len() + rows.len() >= 100_000
            {
                return Err("Select fewer transcripts (64 MiB / 100,000 rows per import)".into());
            }
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            let row: Row =
                serde_json::from_slice(&line).map_err(|_| "Unsupported transcript format")?;
            if let Some(owner) = &row.owner_uid {
                if owner != &self.guard.uid {
                    return Err("Wrong account / Sai tài khoản".into());
                }
            }
            if thread.get_or_insert_with(|| row.thread_id.clone()) != &row.thread_id {
                return Err("Expected one conversation per transcript".into());
            }
            if !row.supported() {
                self.skipped += 1;
                continue;
            }
            let (tid, kind) = row.thread();
            if kind == "user" && row.sender_id != self.guard.uid && row.sender_id != tid {
                return Err("Conversation owner mismatch".into());
            }
            if kind == "group" && row.owner_uid.is_none() {
                self.skipped += 1;
                continue;
            }
            if kind == "user"
                && row.owner_uid.is_none()
                && !outgoing_overlap
                && row.sender_id == self.guard.uid
            {
                outgoing_overlap=core.db.with_bg_read(|c|c.query_row(
                    "SELECT EXISTS(SELECT 1 FROM messages WHERE msg_id=?1 AND thread_id=?2 AND ts=?3 AND direction='me' AND hidden=0 AND trashed=0)",
                    params![row.msg_id,tid,row.timestamp],|r|r.get::<_,bool>(0)))?.map_err(|e|e.to_string())?;
            }
            rows.push(row);
        }
        for row in rows {
            if row.owner_uid.is_some() || outgoing_overlap {
                self.rows.push(row);
            } else {
                self.skipped += 1;
            }
        }
        Ok(())
    }

    /// Match a regular file by name, exact byte length and the checksum in an
    /// existing visible file message. Never load a URL from the source.
    pub fn match_files(
        &mut self,
        core: &AppCore,
        paths: Vec<PathBuf>,
        cancel: &AtomicBool,
    ) -> Result<(), String> {
        let mut names: HashMap<String, Vec<PathBuf>> = HashMap::new();
        for p in paths {
            if let Some(s) = p.file_name().and_then(|n| n.to_str()) {
                names.entry(s.to_owned()).or_default().push(p);
            }
        }
        if names.is_empty() {
            return Ok(());
        }
        let candidate_count = names.values().map(Vec::len).sum::<usize>();
        let mut seen_keys = std::collections::HashSet::new();
        let mut matched_paths = std::collections::HashSet::new();
        let mut cursor = 0i64;
        loop {
            self.check(core, cancel)?;
            let batch=core.db.with_bg_read(|c|->rusqlite::Result<Vec<(i64,String,String,String)>>{
                let mut st=c.prepare("SELECT m.id,m.thread_id,m.msg_id,m.content FROM messages m JOIN conversations c ON c.id=m.thread_id
                    WHERE m.id>?1 AND m.msg_type='share.file' AND m.hidden=0 AND m.trashed=0 AND c.hidden=0
                    AND m.msg_id IS NOT NULL AND length(m.content)<65536 ORDER BY m.id LIMIT 128")?;
                let rows=st.query_map([cursor],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)))?;
                rows.collect()
            })?.map_err(|e|e.to_string())?;
            if batch.is_empty() {
                break;
            }
            for (id, tid, mid, raw) in batch {
                cursor = id;
                let Ok(v) = serde_json::from_str::<Value>(&raw) else {
                    continue;
                };
                let Some(name) = v["title"].as_str() else {
                    continue;
                };
                let Some(candidates) = names.get(name) else {
                    continue;
                };
                let Some(url) = v["href"].as_str() else {
                    continue;
                };
                let key = media_file_key(url);
                if key.is_empty()
                    || seen_keys.contains(&key)
                    || core.db.lookup_local_file(&key).is_some()
                {
                    continue;
                }
                let meta = v["params"]
                    .as_str()
                    .and_then(|s| serde_json::from_str::<Value>(s).ok())
                    .unwrap_or_else(|| v["params"].clone());
                let Some(checksum) = meta["checksum"].as_str().filter(|s| s.len() == 32) else {
                    continue;
                };
                let Some(size) = meta["fileSize"]
                    .as_u64()
                    .or_else(|| meta["fileSize"].as_str()?.parse().ok())
                else {
                    continue;
                };
                let mut matched = None;
                for path in candidates {
                    self.check(core, cancel)?;
                    if size == 0
                        || !path
                            .symlink_metadata()
                            .is_ok_and(|m| m.is_file() && m.len() == size)
                    {
                        continue;
                    }
                    if checksum.eq_ignore_ascii_case(&copy_hash(
                        path,
                        size,
                        &mut std::io::sink(),
                        cancel,
                    )?) {
                        matched = Some(path);
                        break;
                    }
                }
                let Some(path) = matched else { continue };
                seen_keys.insert(key.clone());
                matched_paths.insert(path.clone());
                self.files.push(Attachment {
                    tid,
                    mid,
                    key,
                    name: name.into(),
                    size,
                    checksum: checksum.into(),
                    path: path.clone(),
                });
            }
        }
        self.skipped += candidate_count.saturating_sub(matched_paths.len());
        Ok(())
    }

    #[cfg(test)]
    fn apply(self, core: &AppCore, cancel: &AtomicBool) -> Result<(usize, usize), String> {
        self.apply_with_progress(core, cancel, |_| {})
    }

    pub fn apply_with_progress(
        self,
        core: &AppCore,
        cancel: &AtomicBool,
        mut report: impl FnMut(usize),
    ) -> Result<(usize, usize), String> {
        let _lease = core.sync.reserve_import()?;
        self.check(core, cancel)?;
        let mut added = 0;
        let mut processed = 0;
        for chunk in self.rows.chunks(250) {
            let mut db = core.db.lock()?;
            self.check(core, cancel)?;
            let tx = db.transaction().map_err(|e| e.to_string())?;
            for row in chunk {
                let (tid, _) = row.thread();
                if core.db.is_message_deleted(
                    tid,
                    Some(&row.msg_id),
                    row.cli_msg_id.as_deref(),
                    row.timestamp,
                ) {
                    continue;
                }
                added += insert(&tx, row, &self.guard.uid).map_err(|e| e.to_string())?;
            }
            self.check(core, cancel)?;
            tx.commit().map_err(|e| e.to_string())?;
            processed += chunk.len();
            report(processed);
        }
        let mut copied = 0;
        for f in &self.files {
            self.check(core, cancel)?;
            let dir = super::account_dir(&core.data_dir, &self.guard.uid)
                .ok_or("Invalid account")?
                .join("files")
                .join("imports");
            std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
            let extension = Path::new(&f.name)
                .extension()
                .and_then(|s| s.to_str())
                .filter(|s| s.len() <= 12 && s.bytes().all(|c| c.is_ascii_alphanumeric()))
                .unwrap_or("bin");
            let mut tmp = tempfile::Builder::new()
                .prefix("attachment-")
                .suffix(&format!(".{extension}"))
                .tempfile_in(&dir)
                .map_err(|e| e.to_string())?;
            if !copy_hash(&f.path, f.size, &mut tmp, cancel)?.eq_ignore_ascii_case(&f.checksum) {
                return Err("Source file changed".into());
            }
            tmp.as_file().sync_all().map_err(|e| e.to_string())?;
            let db = core.db.lock()?;
            self.check(core, cancel)?;
            let path = tmp.path().to_string_lossy().into_owned();
            let tx = db.unchecked_transaction().map_err(|e| e.to_string())?;
            let n=tx.execute("INSERT OR IGNORE INTO local_files(file_key,thread_id,msg_id,file_name,local_path,size_bytes,downloaded_at,last_accessed_at)
                SELECT ?1,?2,?3,?4,?5,?6,?7,?7 WHERE EXISTS(SELECT 1 FROM messages m JOIN conversations c ON m.thread_id=c.id WHERE m.thread_id=?2 AND m.msg_id=?3 AND m.msg_type='share.file' AND m.hidden=0 AND m.trashed=0 AND c.hidden=0)",
                params![f.key,f.tid,f.mid,f.name,path,f.size,super::now_seconds()*1000]).map_err(|e|e.to_string())?;
            if n == 1 {
                let (_, file) = tmp.keep().map_err(|e| e.to_string())?;
                if let Err(e) = tx.commit() {
                    let _ = std::fs::remove_file(file);
                    return Err(e.to_string());
                }
                copied += 1;
            }
            processed += 1;
            report(processed);
        }
        Ok((added, copied))
    }
}

fn copy_hash(
    p: &Path,
    expected_size: u64,
    out: &mut impl std::io::Write,
    cancel: &AtomicBool,
) -> Result<String, String> {
    if !p.symlink_metadata().is_ok_and(|m| m.is_file()) {
        return Err("Source changed".into());
    }
    let mut file = File::open(p).map_err(|e| e.to_string())?;
    if !file.metadata().is_ok_and(|m| m.is_file()) {
        return Err("Source changed".into());
    }
    let mut sum = md5::Context::new();
    let mut buf = [0; 65536];
    let mut total = 0u64;
    loop {
        if cancel.load(Ordering::Acquire) {
            return Err("Đã huỷ / Cancelled".into());
        }
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > expected_size {
            return Err("Source file changed".into());
        }
        sum.consume(&buf[..n]);
        out.write_all(&buf[..n]).map_err(|e| e.to_string())?;
    }
    if total != expected_size {
        return Err("Source file changed".into());
    }
    Ok(format!("{:x}", sum.compute()))
}

fn insert(tx: &rusqlite::Transaction<'_>, row: &Row, owner: &str) -> rusqlite::Result<usize> {
    let (tid, kind) = row.thread();
    let direction = if row.sender_id == owner { "me" } else { "them" };
    let cid = row.cli_msg_id.as_deref().filter(|c| numeric(c));
    let added=tx.execute("INSERT INTO messages(thread_id,direction,sender,sender_uid,text,ts,msg_id,cli_msg_id,msg_type,content)
        SELECT ?1,?2,?3,?4,?5,?6,?7,?8,'webchat',''
        WHERE NOT EXISTS(SELECT 1 FROM messages WHERE thread_id=?1 AND msg_id=?7)
        AND NOT EXISTS(SELECT 1 FROM messages WHERE thread_id=?1 AND cli_msg_id=?8)
        AND NOT EXISTS(SELECT 1 FROM messages WHERE thread_id=?1 AND ts=?6 AND direction=?2 AND text=?5 AND sender_uid=?4)
        AND NOT EXISTS(SELECT 1 FROM conversations WHERE id=?1 AND hidden!=0)
        AND NOT EXISTS(SELECT 1 FROM deleted_tombstones WHERE tomb_key IN (?7,?8,?9))",
        params![tid,direction,row.sender_name,row.sender_id,row.text,row.timestamp,row.msg_id,cid,format!("ts:{tid}:{}",row.timestamp)])?;
    if added > 0 {
        tx.execute("INSERT INTO conversations(id,name,conv_type,last_text,last_ts,last_msg_id,last_cli_msg_id,last_msg_type,updated_at)
            VALUES(?1,?2,?3,?4,?5,?6,COALESCE(?7,''),'webchat',?5)
            ON CONFLICT(id) DO UPDATE SET last_text=excluded.last_text,last_ts=excluded.last_ts,last_msg_id=excluded.last_msg_id,last_cli_msg_id=excluded.last_cli_msg_id,last_msg_type='webchat'
            WHERE excluded.last_ts>conversations.last_ts",params![tid,row.thread_name,kind,row.text,row.timestamp,row.msg_id,cid])?;
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    const TEXT: &str = r#"{"ownerUid":"11","threadId":"g22","threadName":"Class","msgId":"123","senderId":"33","timestamp":1700000000000,"text":"hello","type":1}"#;
    fn setup() -> (tempfile::TempDir, AppCore) {
        let dir = tempfile::tempdir().unwrap();
        let (tx, _) = tokio::sync::mpsc::unbounded_channel();
        let app = AppCore::new(dir.path().to_path_buf(), tx).unwrap();
        app.db.switch_account(dir.path(), "11").unwrap();
        app.ctx.lock().unwrap().uid = Some("11".into());
        (dir, app)
    }
    #[test]
    fn offline_import_is_idempotent_and_respects_session() {
        let (_d, app) = setup();
        let cancel = AtomicBool::new(false);
        for n in [1, 0] {
            let mut preview = Preview::new(&app, "11").unwrap();
            preview.transcript(&app, TEXT.as_bytes(), &cancel).unwrap();
            assert_eq!(preview.apply(&app, &cancel).unwrap(), (n, 0));
        }
        assert!(app.db.get_sync_watermarks().is_empty());
        let mut preview = Preview::new(&app, "11").unwrap();
        assert!(preview
            .transcript(&app, TEXT.replace("11", "12").as_bytes(), &cancel)
            .is_err());
        preview
            .transcript(
                &app,
                TEXT.replace("\"ownerUid\":\"11\",", "").as_bytes(),
                &cancel,
            )
            .unwrap();
        assert_eq!(preview.messages(), 0);
        app.bump_session_gen();
        assert!(preview.apply(&app, &cancel).is_err());
    }
    #[test]
    fn shared_group_message_cannot_establish_export_ownership() {
        let (d, app) = setup();
        let cancel = AtomicBool::new(false);
        app.db.cache_message(
            "22",
            "me",
            "Me",
            "hello",
            1700000000000,
            Some("123"),
            None,
            "webchat",
            "",
        );
        let ownerless = TEXT.replace(r#""ownerUid":"11","#, "").replace("33", "11");
        let mixed = format!("{TEXT}\n{ownerless}\n{}", ownerless.replace("123", "124"));
        let mut preview = Preview::new(&app, "11").unwrap();
        preview.transcript(&app, mixed.as_bytes(), &cancel).unwrap();
        assert_eq!((preview.messages(), preview.skipped), (1, 2));
        app.db.switch_account(d.path(), "44").unwrap();
        assert!(preview.apply(&app, &cancel).is_err());
    }

    #[test]
    fn skips_deleted_hidden_and_cancelled() {
        let (_d, app) = setup();
        let cancel = AtomicBool::new(false);
        app.db
            .lock()
            .unwrap()
            .execute("INSERT INTO deleted_tombstones VALUES ('123',1)", [])
            .unwrap();
        let mut preview = Preview::new(&app, "11").unwrap();
        preview.transcript(&app, TEXT.as_bytes(), &cancel).unwrap();
        assert_eq!(preview.apply(&app, &cancel).unwrap(), (0, 0));
        app.db
            .lock()
            .unwrap()
            .execute("INSERT INTO conversations(id,hidden) VALUES('22',1)", [])
            .unwrap();
        let mut preview = Preview::new(&app, "11").unwrap();
        preview
            .transcript(&app, TEXT.replace("123", "456").as_bytes(), &cancel)
            .unwrap();
        assert_eq!(preview.apply(&app, &cancel).unwrap(), (0, 0));
        let preview = Preview::new(&app, "11").unwrap();
        cancel.store(true, Ordering::Release);
        assert!(preview.apply(&app, &cancel).is_err());
    }
    #[test]
    fn file_recovery_requires_exact_content() {
        let (dir, app) = setup();
        let cancel = AtomicBool::new(false);
        let path = dir.path().join("doc.txt");
        let url = "https://example.org/doc.txt";
        let content=serde_json::json!({"href":url,"title":"doc.txt","params":{"fileSize":3,"checksum":"900150983cd24fb0d6963f7d28e17f72"}}).to_string();
        app.db
            .lock()
            .unwrap()
            .execute("INSERT INTO conversations(id) VALUES('22')", [])
            .unwrap();
        app.db.cache_message(
            "22",
            "them",
            "A",
            "doc.txt",
            1700000000000,
            Some("444"),
            None,
            "share.file",
            &content,
        );
        for (bytes, n) in [("xyz", 0), ("abc", 1), ("abc", 0)] {
            std::fs::write(&path, bytes).unwrap();
            let mut preview = Preview::new(&app, "11").unwrap();
            preview
                .match_files(&app, vec![path.clone()], &cancel)
                .unwrap();
            assert_eq!(preview.apply(&app, &cancel).unwrap(), (0, n));
        }
        let saved = app.db.lookup_local_file(&media_file_key(url)).unwrap();
        assert_eq!(std::fs::read_to_string(saved.local_path).unwrap(), "abc");
    }

    #[test]
    fn duplicate_file_key_matches_once_and_copy_hash_enforces_exact_size() {
        let (dir, app) = setup();
        let cancel = AtomicBool::new(false);
        let path = dir.path().join("doc.txt");
        let url = "https://example.org/doc.txt";
        let content = serde_json::json!({"href":url,"title":"doc.txt","params":{"fileSize":3,"checksum":"900150983cd24fb0d6963f7d28e17f72"}}).to_string();
        app.db
            .lock()
            .unwrap()
            .execute("INSERT INTO conversations(id) VALUES('22')", [])
            .unwrap();
        for mid in ["444", "445"] {
            app.db.cache_message(
                "22",
                "them",
                "A",
                "doc.txt",
                1700000000000,
                Some(mid),
                None,
                "share.file",
                &content,
            );
        }
        std::fs::write(&path, b"abc").unwrap();
        let mut preview = Preview::new(&app, "11").unwrap();
        preview
            .match_files(&app, vec![path.clone()], &cancel)
            .unwrap();
        assert_eq!(preview.attachments(), 1);
        assert_eq!(preview.skipped, 0);
        std::fs::write(&path, b"abcd").unwrap();
        assert!(preview.apply(&app, &cancel).is_err());
    }
}
