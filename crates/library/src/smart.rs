//! Smart playlists: saved rule sets evaluated against the library on demand.
//!
//! A [`SmartPlaylist`] is a name, a list of [`Rule`]s combined with AND (`match_all`) or OR,
//! an optional sort column and an optional row limit. Definitions are stored as JSON in the
//! `smart_playlists` table. Evaluation builds one parameterised SQL statement: user text is
//! only ever passed as bound parameters, never interpolated.

use crate::db::{row_to_track, Library, Result, TRACK_COLUMNS};
use crate::model::{SortBy, TrackRow};
use crate::tags::parse_key_tag;
use djcraft_analysis::Key;
use rusqlite::{params, types::Value, OptionalExtension};
use serde::{Deserialize, Serialize};

const DAY: i64 = 86_400;
/// Safety cap when a smart playlist has no explicit limit.
const MAX_ROWS: u32 = 100_000;

/// Track attribute a rule tests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Field {
    /// Title tag.
    Title,
    /// Artist tag.
    Artist,
    /// Album tag.
    Album,
    /// Genre tag.
    Genre,
    /// Comment tag.
    Comment,
    /// Tempo in BPM.
    Bpm,
    /// Musical key (Camelot code such as `8A`, or a note name).
    Key,
    /// Release year.
    Year,
    /// Rating 0-5.
    Rating,
    /// Number of plays.
    PlayCount,
    /// Duration in seconds (or `m:ss`).
    Duration,
    /// Days since the track was added to the library.
    Added,
    /// Days since the track was last played (`never` is also accepted).
    LastPlayed,
    /// Whether background analysis has run (`yes` / `no`).
    Analyzed,
}

impl Field {
    /// All fields in UI order.
    pub const ALL: [Field; 14] = [
        Field::Title,
        Field::Artist,
        Field::Album,
        Field::Genre,
        Field::Comment,
        Field::Bpm,
        Field::Key,
        Field::Year,
        Field::Rating,
        Field::PlayCount,
        Field::Duration,
        Field::Added,
        Field::LastPlayed,
        Field::Analyzed,
    ];

    /// Human label.
    pub fn label(self) -> &'static str {
        match self {
            Field::Title => "Title",
            Field::Artist => "Artist",
            Field::Album => "Album",
            Field::Genre => "Genre",
            Field::Comment => "Comment",
            Field::Bpm => "BPM",
            Field::Key => "Key",
            Field::Year => "Year",
            Field::Rating => "Rating",
            Field::PlayCount => "Play count",
            Field::Duration => "Duration (s)",
            Field::Added => "Added (days ago)",
            Field::LastPlayed => "Last played (days ago)",
            Field::Analyzed => "Analyzed",
        }
    }

    /// Operators that make sense for this field.
    pub fn operators(self) -> &'static [Operator] {
        use Operator::*;
        match self {
            Field::Title | Field::Artist | Field::Album | Field::Genre | Field::Comment => {
                &[Contains, NotContains, Is, IsNot, StartsWith]
            }
            Field::Key => &[Is, IsNot, CompatibleWith],
            Field::Analyzed => &[Is, IsNot],
            _ => &[Is, IsNot, GreaterThan, LessThan, Between],
        }
    }

    fn text_column(self) -> Option<&'static str> {
        match self {
            Field::Title => Some("t.title"),
            Field::Artist => Some("t.artist"),
            Field::Album => Some("t.album"),
            Field::Genre => Some("t.genre"),
            Field::Comment => Some("t.comment"),
            _ => None,
        }
    }
}

/// Comparison operator.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Operator {
    /// Text contains the value (case-insensitive).
    Contains,
    /// Text does not contain the value.
    NotContains,
    /// Equals the value.
    Is,
    /// Differs from the value.
    IsNot,
    /// Text starts with the value.
    StartsWith,
    /// Greater than.
    GreaterThan,
    /// Less than.
    LessThan,
    /// Between `value` and `value2` (inclusive).
    Between,
    /// Harmonically compatible with the given key (Camelot neighbours).
    CompatibleWith,
}

impl Operator {
    /// Human label.
    pub fn label(self) -> &'static str {
        match self {
            Operator::Contains => "contains",
            Operator::NotContains => "does not contain",
            Operator::Is => "is",
            Operator::IsNot => "is not",
            Operator::StartsWith => "starts with",
            Operator::GreaterThan => ">",
            Operator::LessThan => "<",
            Operator::Between => "between",
            Operator::CompatibleWith => "compatible with",
        }
    }
}

/// One condition of a smart playlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Rule {
    /// Attribute tested.
    pub field: Field,
    /// Comparison.
    pub op: Operator,
    /// Operand (always text; parsed according to the field).
    pub value: String,
    /// Second operand, only used by [`Operator::Between`].
    #[serde(default)]
    pub value2: String,
}

impl Rule {
    /// New rule.
    pub fn new(field: Field, op: Operator, value: impl Into<String>) -> Self {
        Self { field, op, value: value.into(), value2: String::new() }
    }

    /// New `between` rule.
    pub fn between(field: Field, a: impl Into<String>, b: impl Into<String>) -> Self {
        Self { field, op: Operator::Between, value: a.into(), value2: b.into() }
    }

    /// An empty rule for the editor.
    pub fn blank() -> Self {
        Self::new(Field::Title, Operator::Contains, "")
    }

    /// SQL fragment and bound parameters, or `None` when the rule is incomplete or
    /// unparsable (such rules are ignored so the editor can show live results while typing).
    fn to_sql(&self, now: i64) -> Option<(String, Vec<Value>)> {
        if !self.field.operators().contains(&self.op) {
            return None;
        }
        let v = self.value.trim();
        if let Some(col) = self.field.text_column() {
            if v.is_empty() && !matches!(self.op, Operator::Is | Operator::IsNot) {
                return None;
            }
            let like = |pat: String| Value::Text(pat);
            return Some(match self.op {
                Operator::Contains => {
                    (format!("{col} LIKE ? ESCAPE '\\'"), vec![like(format!("%{}%", esc(v)))])
                }
                Operator::NotContains => {
                    (format!("{col} NOT LIKE ? ESCAPE '\\'"), vec![like(format!("%{}%", esc(v)))])
                }
                Operator::StartsWith => {
                    (format!("{col} LIKE ? ESCAPE '\\'"), vec![like(format!("{}%", esc(v)))])
                }
                Operator::Is => (format!("{col} = ? COLLATE NOCASE"), vec![Value::Text(v.to_string())]),
                _ => (format!("{col} != ? COLLATE NOCASE"), vec![Value::Text(v.to_string())]),
            });
        }
        match self.field {
            Field::Key => self.key_sql(v),
            Field::Analyzed => {
                let b = match v.to_ascii_lowercase().as_str() {
                    "yes" | "true" | "1" | "analyzed" => true,
                    "no" | "false" | "0" => false,
                    _ => return None,
                };
                let want = if self.op == Operator::Is { b } else { !b };
                Some(("t.analyzed = ?".into(), vec![Value::Integer(want as i64)]))
            }
            Field::Bpm => self.number_sql("t.bpm", true, true, parse_num),
            Field::Year => self.number_sql("t.year", true, false, parse_num),
            Field::Rating => self.number_sql("t.rating", false, false, parse_num),
            Field::PlayCount => self.number_sql("t.play_count", false, false, parse_num),
            Field::Duration => self.number_sql("t.duration", false, true, parse_duration),
            Field::Added => self.days_sql("t.added", false, now),
            Field::LastPlayed => self.days_sql("t.last_played", true, now),
            _ => None,
        }
    }

    fn key_sql(&self, v: &str) -> Option<(String, Vec<Value>)> {
        let k: Key = parse_key_tag(v)?;
        let (root, minor) = (k.root as i64, k.minor as i64);
        match self.op {
            Operator::Is => Some((
                "(t.key_root = ? AND t.key_minor = ?)".into(),
                vec![Value::Integer(root), Value::Integer(minor)],
            )),
            Operator::IsNot => Some((
                "(t.key_root IS NULL OR NOT (t.key_root = ? AND t.key_minor = ?))".into(),
                vec![Value::Integer(root), Value::Integer(minor)],
            )),
            Operator::CompatibleWith => {
                let c = k.camelot();
                let n: i64 = c.get(..c.len().checked_sub(1)?)?.parse().ok()?;
                let minus = (n - 2).rem_euclid(12) + 1;
                let plus = n % 12 + 1;
                Some((
                    "((t.key_minor = ? AND t.key_camelot_num IN (?, ?, ?)) OR (t.key_minor = ? AND t.key_camelot_num = ?))"
                        .into(),
                    vec![
                        Value::Integer(minor),
                        Value::Integer(n),
                        Value::Integer(minus),
                        Value::Integer(plus),
                        Value::Integer(1 - minor),
                        Value::Integer(n),
                    ],
                ))
            }
            _ => None,
        }
    }

    /// Numeric comparison. `nullable` columns never match `>`/`<`/`between` when NULL and
    /// always match "is not". `fuzzy` makes "is" tolerant (BPM within 0.5, duration within 1 s).
    fn number_sql(
        &self,
        col: &str,
        nullable: bool,
        fuzzy: bool,
        parse: fn(&str) -> Option<f64>,
    ) -> Option<(String, Vec<Value>)> {
        let a = parse(self.value.trim())?;
        let f = |x: f64| Value::Real(x);
        let eq = if fuzzy { format!("ABS({col} - ?) < 0.5") } else { format!("{col} = ?") };
        let null_or = |s: String| if nullable { format!("({col} IS NULL OR {s})") } else { s };
        Some(match self.op {
            Operator::Is => (eq, vec![f(a)]),
            Operator::IsNot => (null_or(format!("NOT ({eq})")), vec![f(a)]),
            Operator::GreaterThan => (format!("{col} > ?"), vec![f(a)]),
            Operator::LessThan => (format!("{col} < ?"), vec![f(a)]),
            Operator::Between => {
                let b = parse(self.value2.trim())?;
                (format!("{col} BETWEEN ? AND ?"), vec![f(a.min(b)), f(a.max(b))])
            }
            _ => return None,
        })
    }

    /// "Days ago" comparison on a unix-seconds column. `Lt N` means more recent than N days,
    /// `Gt N` older than N days (never-played tracks count as older).
    fn days_sql(&self, col: &str, nullable: bool, now: i64) -> Option<(String, Vec<Value>)> {
        let v = self.value.trim();
        if nullable && v.eq_ignore_ascii_case("never") {
            return match self.op {
                Operator::Is => Some((format!("{col} IS NULL"), vec![])),
                Operator::IsNot => Some((format!("{col} IS NOT NULL"), vec![])),
                _ => None,
            };
        }
        let a = parse_num(v).filter(|d| *d >= 0.0)?;
        let at = |d: f64| now - (d * DAY as f64) as i64;
        let int = |x: i64| Value::Integer(x);
        let null_or = |s: String| if nullable { format!("({col} IS NULL OR {s})") } else { s };
        Some(match self.op {
            Operator::LessThan => (format!("{col} > ?"), vec![int(at(a))]),
            Operator::GreaterThan => (null_or(format!("{col} < ?")), vec![int(at(a))]),
            Operator::Is => (format!("({col} <= ? AND {col} > ?)"), vec![int(at(a)), int(at(a + 1.0))]),
            Operator::IsNot => {
                (null_or(format!("NOT ({col} <= ? AND {col} > ?)")), vec![int(at(a)), int(at(a + 1.0))])
            }
            Operator::Between => {
                let b = parse_num(self.value2.trim()).filter(|d| *d >= 0.0)?;
                (format!("({col} <= ? AND {col} >= ?)"), vec![int(at(a.min(b))), int(at(a.max(b)))])
            }
            _ => return None,
        })
    }
}

fn esc(s: &str) -> String {
    s.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")
}

fn parse_num(s: &str) -> Option<f64> {
    s.parse::<f64>().ok().filter(|x| x.is_finite())
}

/// Seconds, or `m:ss` / `h:mm:ss`.
fn parse_duration(s: &str) -> Option<f64> {
    if !s.contains(':') {
        return parse_num(s);
    }
    let mut total = 0.0;
    for part in s.split(':') {
        total = total * 60.0 + parse_num(part.trim())?;
    }
    Some(total)
}

/// A saved smart playlist.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SmartPlaylist {
    /// Database id (0 until saved).
    #[serde(skip)]
    pub id: i64,
    /// Display name.
    #[serde(skip)]
    pub name: String,
    /// `true`: every rule must match; `false`: any rule.
    pub match_all: bool,
    /// Conditions.
    pub rules: Vec<Rule>,
    /// Sort column.
    pub sort: SortBy,
    /// Reverse the sort.
    pub descending: bool,
    /// Maximum number of tracks.
    pub limit: Option<u32>,
}

impl SmartPlaylist {
    /// New unsaved smart playlist with one blank rule.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            id: 0,
            name: name.into(),
            match_all: true,
            rules: vec![Rule::blank()],
            sort: SortBy::Artist,
            descending: false,
            limit: None,
        }
    }
}

impl Library {
    /// Create a smart playlist; returns its id.
    pub fn create_smart_playlist(&mut self, sp: &SmartPlaylist) -> Result<i64> {
        let pos: i64 =
            self.conn
                .query_row("SELECT COALESCE(MAX(position), 0) + 1 FROM smart_playlists", [], |r| r.get(0))?;
        self.conn.execute(
            "INSERT INTO smart_playlists (name, position, definition) VALUES (?1, ?2, ?3)",
            params![sp.name, pos, serde_json::to_string(sp)?],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Overwrite a smart playlist (name and rules).
    pub fn update_smart_playlist(&mut self, sp: &SmartPlaylist) -> Result<()> {
        self.conn.execute(
            "UPDATE smart_playlists SET name=?2, definition=?3 WHERE id=?1",
            params![sp.id, sp.name, serde_json::to_string(sp)?],
        )?;
        Ok(())
    }

    /// Delete a smart playlist.
    pub fn delete_smart_playlist(&mut self, id: i64) -> Result<()> {
        self.conn.execute("DELETE FROM smart_playlists WHERE id=?1", params![id])?;
        Ok(())
    }

    /// One smart playlist.
    pub fn smart_playlist(&self, id: i64) -> Result<Option<SmartPlaylist>> {
        let row: Option<(i64, String, String)> = self
            .conn
            .query_row("SELECT id, name, definition FROM smart_playlists WHERE id=?1", params![id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        row.map(|(id, name, def)| decode(id, name, &def)).transpose()
    }

    /// All smart playlists in creation order. Rows with unreadable definitions are skipped.
    pub fn smart_playlists(&self) -> Result<Vec<SmartPlaylist>> {
        let mut stmt =
            self.conn.prepare("SELECT id, name, definition FROM smart_playlists ORDER BY position, id")?;
        let rows = stmt.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, String>(2)?)))?;
        Ok(rows.filter_map(|r| r.ok()).filter_map(|(id, name, def)| decode(id, name, &def).ok()).collect())
    }

    /// Evaluate a smart playlist (saved or not) against the library.
    pub fn evaluate(&self, sp: &SmartPlaylist) -> Result<Vec<TrackRow>> {
        self.evaluate_at(sp, chrono::Utc::now().timestamp())
    }

    /// Evaluate with an explicit "now" (unix seconds), for deterministic tests.
    pub fn evaluate_at(&self, sp: &SmartPlaylist, now: i64) -> Result<Vec<TrackRow>> {
        let (sql, args) = build_sql(sp, now);
        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(rusqlite::params_from_iter(args.iter()), row_to_track)?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    }
}

fn decode(id: i64, name: String, def: &str) -> Result<SmartPlaylist> {
    let mut sp: SmartPlaylist = serde_json::from_str(def)?;
    sp.id = id;
    sp.name = name;
    Ok(sp)
}

fn build_sql(sp: &SmartPlaylist, now: i64) -> (String, Vec<Value>) {
    let mut sql = format!("SELECT {TRACK_COLUMNS} FROM tracks t");
    let mut args = Vec::new();
    let mut parts = Vec::new();
    for rule in &sp.rules {
        if let Some((frag, vals)) = rule.to_sql(now) {
            parts.push(format!("({frag})"));
            args.extend(vals);
        }
    }
    if !parts.is_empty() {
        sql.push_str(" WHERE ");
        sql.push_str(&parts.join(if sp.match_all { " AND " } else { " OR " }));
    }
    sql.push_str(" ORDER BY ");
    sql.push_str(&sp.sort.order_sql(sp.descending));
    sql.push_str(&format!(" LIMIT {}", sp.limit.unwrap_or(MAX_ROWS).clamp(1, MAX_ROWS)));
    (sql, args)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tags::FileTags;
    use std::path::Path;

    const NOW: i64 = 2_000_000_000;

    struct Fixture {
        lib: Library,
        ids: Vec<i64>,
    }

    /// Five tracks with distinct attributes.
    fn fixture() -> Fixture {
        let mut lib = Library::open_in_memory().unwrap();
        let mk = |lib: &mut Library,
                  name: &str,
                  artist: &str,
                  album: &str,
                  genre: &str,
                  bpm,
                  key: Option<&str>| {
            let tags = FileTags {
                title: name.into(),
                artist: artist.into(),
                album: album.into(),
                genre: genre.into(),
                comment: format!("note {name}"),
                year: Some(2000 + name.len() as i32),
                bpm,
                key: key.map(String::from),
                duration_secs: 100.0 + name.len() as f64 * 10.0,
                ..Default::default()
            };
            lib.upsert_track(Path::new(&format!("/m/{name}.mp3")), &tags, 1, 1).unwrap().0
        };
        let a = mk(&mut lib, "Alpha", "Zed", "First", "House", Some(124.0), Some("8A"));
        let b = mk(&mut lib, "Beta", "Amy", "Second", "Techno", Some(132.0), Some("8B"));
        let c = mk(&mut lib, "Gamma_1", "Amy", "100% Hits", "Techno", Some(140.0), Some("9A"));
        let d = mk(&mut lib, "Delta", "Bob", "First", "Drum & Bass", Some(174.0), Some("3A"));
        let e = mk(&mut lib, "Eps", "Cat", "", "", None, None);
        // added: a 1 day ago, b 10 days, c 40, d 100, e now.
        for (id, days) in [(a, 1), (b, 10), (c, 40), (d, 100), (e, 0)] {
            lib.conn
                .execute("UPDATE tracks SET added=?2 WHERE id=?1", params![id, NOW - days * DAY - 5])
                .unwrap();
        }
        lib.set_rating(a, 5).unwrap();
        lib.set_rating(b, 3).unwrap();
        lib.set_rating(c, 1).unwrap();
        // play counts / last played: a played 2 days ago x3, b played 20 days ago x1.
        lib.conn
            .execute(
                "UPDATE tracks SET play_count=3, last_played=?2 WHERE id=?1",
                params![a, NOW - 2 * DAY - 5],
            )
            .unwrap();
        lib.conn
            .execute(
                "UPDATE tracks SET play_count=1, last_played=?2 WHERE id=?1",
                params![b, NOW - 20 * DAY - 5],
            )
            .unwrap();
        lib.conn.execute("UPDATE tracks SET analyzed=1 WHERE id IN (?1, ?2)", params![a, b]).unwrap();
        Fixture { lib, ids: vec![a, b, c, d, e] }
    }

    fn titles(f: &Fixture, rules: Vec<Rule>, all: bool) -> Vec<String> {
        let mut sp = SmartPlaylist::new("t");
        sp.rules = rules;
        sp.match_all = all;
        sp.sort = SortBy::Title;
        let mut t: Vec<String> = f.lib.evaluate_at(&sp, NOW).unwrap().into_iter().map(|r| r.title).collect();
        t.sort();
        t
    }

    fn one(rule: Rule) -> Vec<String> {
        titles(&fixture(), vec![rule], true)
    }

    #[test]
    fn text_operators() {
        use Operator::*;
        assert_eq!(one(Rule::new(Field::Artist, Contains, "am")), ["Beta", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Artist, NotContains, "am")), ["Alpha", "Delta", "Eps"]);
        assert_eq!(one(Rule::new(Field::Artist, Is, "AMY")), ["Beta", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Artist, IsNot, "amy")), ["Alpha", "Delta", "Eps"]);
        assert_eq!(one(Rule::new(Field::Title, StartsWith, "de")), ["Delta"]);
        assert_eq!(one(Rule::new(Field::Genre, Contains, "drum")), ["Delta"]);
        assert_eq!(one(Rule::new(Field::Comment, Contains, "note eps")), ["Eps"]);
        assert_eq!(one(Rule::new(Field::Album, Is, "")), ["Eps"]);
    }

    #[test]
    fn like_wildcards_are_literal_and_sql_is_not_injectable() {
        use Operator::*;
        assert_eq!(one(Rule::new(Field::Album, Contains, "100%")), ["Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Album, Contains, "%")), ["Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Title, Contains, "_")), ["Gamma_1"]);
        assert!(one(Rule::new(Field::Title, Is, "x' OR '1'='1")).is_empty());
        let f = fixture();
        assert!(
            titles(&f, vec![Rule::new(Field::Title, Contains, "'; DROP TABLE tracks; --")], true).is_empty()
        );
        assert_eq!(f.lib.track_count().unwrap(), 5);
    }

    #[test]
    fn numeric_operators() {
        use Operator::*;
        assert_eq!(one(Rule::new(Field::Bpm, Is, "132")), ["Beta"]);
        assert_eq!(one(Rule::new(Field::Bpm, Is, "132.3")), ["Beta"]);
        assert_eq!(one(Rule::new(Field::Bpm, IsNot, "132")), ["Alpha", "Delta", "Eps", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Bpm, GreaterThan, "135")), ["Delta", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Bpm, LessThan, "130")), ["Alpha"]);
        assert_eq!(one(Rule::between(Field::Bpm, "130", "145")), ["Beta", "Gamma_1"]);
        assert_eq!(one(Rule::between(Field::Bpm, "145", "130")), ["Beta", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Rating, GreaterThan, "2")), ["Alpha", "Beta"]);
        assert_eq!(one(Rule::new(Field::Rating, Is, "0")), ["Delta", "Eps"]);
        assert_eq!(one(Rule::new(Field::Rating, IsNot, "5")), ["Beta", "Delta", "Eps", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::PlayCount, GreaterThan, "0")), ["Alpha", "Beta"]);
        assert_eq!(one(Rule::new(Field::PlayCount, Is, "3")), ["Alpha"]);
        assert_eq!(one(Rule::new(Field::Year, Is, "2005")), ["Alpha", "Delta"]);
        assert_eq!(one(Rule::new(Field::Year, LessThan, "2005")), ["Beta", "Eps"]);
        assert_eq!(one(Rule::between(Field::Year, "2004", "2006")), ["Alpha", "Beta", "Delta"]);
    }

    #[test]
    fn duration_parses_seconds_and_mss() {
        use Operator::*;
        // durations: Alpha 150, Beta 140, Gamma_1 170, Delta 150, Eps 130.
        assert_eq!(one(Rule::new(Field::Duration, GreaterThan, "2:45")), ["Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Duration, LessThan, "135")), ["Eps"]);
        assert_eq!(one(Rule::new(Field::Duration, Is, "2:30")), ["Alpha", "Delta"]);
        assert_eq!(one(Rule::between(Field::Duration, "2:15", "2:25")), ["Beta"]);
    }

    #[test]
    fn key_operators() {
        use Operator::*;
        assert_eq!(one(Rule::new(Field::Key, Is, "8A")), ["Alpha"]);
        assert_eq!(one(Rule::new(Field::Key, Is, "Am")), ["Alpha"]);
        assert_eq!(one(Rule::new(Field::Key, IsNot, "8A")), ["Beta", "Delta", "Eps", "Gamma_1"]);
        // 8A is compatible with 8A, 8B, 7A, 9A.
        assert_eq!(one(Rule::new(Field::Key, CompatibleWith, "8A")), ["Alpha", "Beta", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Key, CompatibleWith, "4A")), ["Delta"]);
        // Wrap-around: 12A is compatible with 1A / 11A / 12B only.
        assert!(one(Rule::new(Field::Key, CompatibleWith, "12A")).is_empty());
    }

    #[test]
    fn date_operators() {
        use Operator::*;
        assert_eq!(one(Rule::new(Field::Added, LessThan, "7")), ["Alpha", "Eps"]);
        assert_eq!(one(Rule::new(Field::Added, GreaterThan, "30")), ["Delta", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Added, Is, "10")), ["Beta"]);
        assert_eq!(one(Rule::new(Field::Added, IsNot, "10")), ["Alpha", "Delta", "Eps", "Gamma_1"]);
        assert_eq!(one(Rule::between(Field::Added, "5", "50")), ["Beta", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::LastPlayed, LessThan, "7")), ["Alpha"]);
        // Never-played tracks count as "older than".
        assert_eq!(one(Rule::new(Field::LastPlayed, GreaterThan, "7")), ["Beta", "Delta", "Eps", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::LastPlayed, Is, "never")), ["Delta", "Eps", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::LastPlayed, IsNot, "never")), ["Alpha", "Beta"]);
        assert_eq!(one(Rule::new(Field::LastPlayed, Is, "2")), ["Alpha"]);
        assert_eq!(one(Rule::between(Field::LastPlayed, "15", "25")), ["Beta"]);
    }

    #[test]
    fn analyzed_operator() {
        use Operator::*;
        assert_eq!(one(Rule::new(Field::Analyzed, Is, "yes")), ["Alpha", "Beta"]);
        assert_eq!(one(Rule::new(Field::Analyzed, Is, "no")), ["Delta", "Eps", "Gamma_1"]);
        assert_eq!(one(Rule::new(Field::Analyzed, IsNot, "yes")), ["Delta", "Eps", "Gamma_1"]);
    }

    #[test]
    fn match_all_vs_any_and_incomplete_rules() {
        use Operator::*;
        let f = fixture();
        let rules = vec![Rule::new(Field::Genre, Is, "techno"), Rule::new(Field::Bpm, GreaterThan, "135")];
        assert_eq!(titles(&f, rules.clone(), true), ["Gamma_1"]);
        assert_eq!(titles(&f, rules, false), ["Beta", "Delta", "Gamma_1"]);
        // Blank / invalid / wrong-operator rules are ignored; no rules means everything.
        let ignored = vec![
            Rule::blank(),
            Rule::new(Field::Bpm, GreaterThan, "abc"),
            Rule::new(Field::Title, GreaterThan, "x"),
            Rule::new(Field::Key, Is, "zz"),
        ];
        assert_eq!(titles(&f, ignored, true).len(), 5);
        assert_eq!(titles(&f, vec![], false).len(), 5);
    }

    #[test]
    fn sort_and_limit() {
        let f = fixture();
        let mut sp = SmartPlaylist::new("top");
        sp.rules = vec![Rule::new(Field::Bpm, Operator::GreaterThan, "0")];
        sp.sort = SortBy::Bpm;
        sp.descending = true;
        sp.limit = Some(2);
        let r = f.lib.evaluate_at(&sp, NOW).unwrap();
        assert_eq!(r.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Delta", "Gamma_1"]);
        sp.descending = false;
        let r = f.lib.evaluate_at(&sp, NOW).unwrap();
        assert_eq!(r.iter().map(|t| t.title.as_str()).collect::<Vec<_>>(), ["Alpha", "Beta"]);
    }

    #[test]
    fn crud_roundtrip() {
        let mut f = fixture();
        let mut sp = SmartPlaylist::new("Peak");
        sp.rules = vec![
            Rule::between(Field::Bpm, "128", "140"),
            Rule::new(Field::Key, Operator::CompatibleWith, "8A"),
        ];
        sp.sort = SortBy::Bpm;
        sp.limit = Some(10);
        let id = f.lib.create_smart_playlist(&sp).unwrap();
        let other = f.lib.create_smart_playlist(&SmartPlaylist::new("Other")).unwrap();
        let list = f.lib.smart_playlists().unwrap();
        assert_eq!(list.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["Peak", "Other"]);
        let mut loaded = f.lib.smart_playlist(id).unwrap().unwrap();
        assert_eq!(loaded.rules, sp.rules);
        assert_eq!(loaded.limit, Some(10));
        assert_eq!(loaded.sort, SortBy::Bpm);
        assert_eq!(f.lib.evaluate_at(&loaded, NOW).unwrap().len(), 2);
        loaded.name = "Renamed".into();
        loaded.rules.pop();
        f.lib.update_smart_playlist(&loaded).unwrap();
        let again = f.lib.smart_playlist(id).unwrap().unwrap();
        assert_eq!(again.name, "Renamed");
        assert_eq!(again.rules.len(), 1);
        f.lib.delete_smart_playlist(other).unwrap();
        assert_eq!(f.lib.smart_playlists().unwrap().len(), 1);
        assert!(f.lib.smart_playlist(other).unwrap().is_none());
        assert_eq!(f.ids.len(), 5);
    }
}
