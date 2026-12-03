use auler_domain::model::TermKey;
use rusqlite::Connection;
use serde::{Deserialize, Serialize};

use crate::{Result, StoreError, Workspace, read};

const KEY: &str = "ai_history_v1";
const MAX_BYTES: usize = 1024 * 1024;
pub const AI_HISTORY_LIMIT: usize = 12;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AiWork {
    Workbook,
    Memo,
    Explain,
    Alternatives,
    Notice,
    Handover,
    Conversation,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AiResult {
    Review(i64),
    Text {
        content: String,
        source: String,
        citations: Vec<String>,
    },
    Conversation {
        prompt: String,
        reply: String,
        attachments: Vec<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        review: Option<i64>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AiHistoryEntry {
    pub term: TermKey,
    pub work: AiWork,
    pub at_ms: i64,
    pub result: AiResult,
}

#[derive(Default, Debug, Serialize, Deserialize)]
pub struct AiHistory {
    pub retain: bool,
    pub entries: Vec<AiHistoryEntry>,
}

impl Workspace {
    pub fn ai_history(&self) -> Result<AiHistory> {
        load(&self.reader)
    }

    pub fn set_ai_history_retention(
        &self,
        retain: bool,
        recent: Vec<AiHistoryEntry>,
    ) -> Result<()> {
        self.writer.call(move |writer| {
            if !retain {
                let previous: i32 =
                    writer
                        .conn
                        .pragma_query_value(None, "secure_delete", |row| row.get(0))?;
                writer.conn.pragma_update(None, "secure_delete", 1)?;
                let deleted = writer
                    .conn
                    .execute("DELETE FROM meta WHERE key = ?1", [KEY]);
                let restore = writer.conn.pragma_update(None, "secure_delete", previous);
                deleted?;
                restore?;
                return Ok(());
            }
            let mut history = load(&writer.conn)?;
            history.retain = true;
            for entry in recent {
                if !history.entries.contains(&entry) {
                    history.entries.push(entry);
                }
            }
            history
                .entries
                .sort_by_key(|entry| std::cmp::Reverse(entry.at_ms));
            save(&writer.conn, &mut history)
        })
    }

    pub fn record_ai_result(&self, entry: AiHistoryEntry) -> Result<()> {
        self.writer.call(move |writer| {
            let mut history = load(&writer.conn)?;
            if history.retain {
                history.entries.insert(0, entry);
                save(&writer.conn, &mut history)?;
            }
            Ok(())
        })
    }
}

fn load(conn: &Connection) -> Result<AiHistory> {
    read::meta(conn, KEY)?.map_or_else(
        || Ok(AiHistory::default()),
        |value| {
            if value.len() > MAX_BYTES {
                return Err(StoreError::Invalid(
                    "AI history exceeds the workspace limit".into(),
                ));
            }
            Ok(serde_json::from_str(&value)?)
        },
    )
}

fn save(conn: &Connection, history: &mut AiHistory) -> Result<()> {
    history.entries.truncate(AI_HISTORY_LIMIT);
    let value = loop {
        let value = serde_json::to_string(&history)?;
        if value.len() <= MAX_BYTES {
            break value;
        }
        if history.entries.len() < 2 {
            return Err(StoreError::Invalid(
                "AI history exceeds the workspace limit".into(),
            ));
        }
        history.entries.pop();
    };
    conn.execute(
        "INSERT INTO meta(key, value) VALUES(?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        (KEY, value),
    )?;
    Ok(())
}
