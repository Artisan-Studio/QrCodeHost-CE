//! The import report: counts per category, every skipped / renamed /
//! warned row with its source id. Serialisable (`--report-json`) and
//! printable.

use crate::static_payload::Fidelity;
use serde::Serialize;
use std::collections::BTreeMap;
use std::fmt::Write as _;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Entity {
    User,
    Dynamic,
    Static,
}

impl Entity {
    pub fn label(self) -> &'static str {
        match self {
            Entity::User => "user",
            Entity::Dynamic => "dynamic",
            Entity::Static => "static",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Imported, but something was adjusted or looks wrong.
    Warning,
    /// The row was NOT imported.
    Skipped,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueKind {
    // users
    UnknownRole,
    UsernameRenamed,
    EmailDropped,
    NoPasswordHash,
    NoSuperUser,
    // qr codes (both kinds)
    OrphanOwner,
    CreatedByFallback,
    BadTimestamp,
    AmbiguousLocalTime,
    NonexistentLocalTime,
    UnsupportedFormat,
    EmptyLabel,
    // dynamic
    InvalidIdentifier,
    DuplicateIdentifier,
    CaseCollidingIdentifier,
    InvalidLink,
    UnknownState,
    NegativeScanCount,
    // static
    StaticDegraded,
    StaticTooLarge,
    StaticEmpty,
    StaticSkippedUnrecoverable,
}

impl IssueKind {
    /// The snake_case name used in the JSON report.
    pub fn name(self) -> String {
        serde_json::to_string(&self)
            .map(|s| s.trim_matches('"').to_owned())
            .unwrap_or_default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Issue {
    pub entity: Entity,
    pub kind: IssueKind,
    pub severity: Severity,
    /// Source row id (`None` for whole-run issues).
    pub source_id: Option<i64>,
    pub message: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Counts {
    pub read: usize,
    pub imported: usize,
    pub skipped: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UserRename {
    pub source_id: i64,
    pub original: String,
    pub username: String,
    pub email: Option<String>,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StaticInfo {
    pub source_id: i64,
    pub original_type: String,
    pub fidelity: Fidelity,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    pub source_tz: String,
    pub users: Counts,
    pub dynamic: Counts,
    pub statics: Counts,
    pub issues: Vec<Issue>,
    pub renamed_users: Vec<UserRename>,
    /// One entry per imported static code (original PHP type + how well the
    /// payload was recovered).
    pub static_codes: Vec<StaticInfo>,
    /// Original `format` value -> number of imported codes using it.
    pub formats: BTreeMap<String, usize>,
    pub strict: bool,
    /// Filled by the runner after the target write.
    pub dry_run: bool,
    pub committed: bool,
}

impl Report {
    pub(crate) fn push(
        &mut self,
        entity: Entity,
        kind: IssueKind,
        severity: Severity,
        source_id: Option<i64>,
        message: impl Into<String>,
    ) {
        self.issues.push(Issue {
            entity,
            kind,
            severity,
            source_id,
            message: message.into(),
        });
    }

    pub fn skipped_issues(&self) -> impl Iterator<Item = &Issue> {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Skipped)
    }

    /// Number of rows NOT imported.
    pub fn total_skipped(&self) -> usize {
        self.users.skipped + self.dynamic.skipped + self.statics.skipped
    }

    pub fn warning_count(&self) -> usize {
        self.issues
            .iter()
            .filter(|i| i.severity == Severity::Warning)
            .count()
    }

    /// `--strict` fails the run when any row would have been skipped.
    pub fn strict_violation(&self) -> bool {
        self.strict && self.total_skipped() > 0
    }

    pub fn issue_count(&self, kind: IssueKind) -> usize {
        self.issues.iter().filter(|i| i.kind == kind).count()
    }

    pub fn static_fidelity_counts(&self) -> BTreeMap<&'static str, usize> {
        let mut m = BTreeMap::new();
        for s in &self.static_codes {
            let k = match s.fidelity {
                Fidelity::Exact => "exact",
                Fidelity::Reconstructed => "reconstructed",
                Fidelity::Degraded => "degraded",
            };
            *m.entry(k).or_insert(0) += 1;
        }
        m
    }

    /// Human-readable report.
    pub fn to_text(&self) -> String {
        let mut s = String::new();
        let mode = if self.committed {
            "COMMITTED"
        } else if self.dry_run {
            "DRY RUN (nothing was written; pass --commit to import)"
        } else {
            "NOT WRITTEN"
        };
        let _ = writeln!(s, "== qr-import report: {mode} ==");
        let _ = writeln!(
            s,
            "source time zone: {}   strict: {}",
            self.source_tz, self.strict
        );
        let _ = writeln!(s);
        let _ = writeln!(
            s,
            "{:<16}{:>8}{:>10}{:>9}",
            "", "read", "imported", "skipped"
        );
        for (name, c) in [
            ("users", &self.users),
            ("dynamic codes", &self.dynamic),
            ("static codes", &self.statics),
        ] {
            let _ = writeln!(
                s,
                "{:<16}{:>8}{:>10}{:>9}",
                name, c.read, c.imported, c.skipped
            );
        }

        if !self.renamed_users.is_empty() {
            let _ = writeln!(s, "\nUsers renamed ({}):", self.renamed_users.len());
            for r in &self.renamed_users {
                let _ = write!(
                    s,
                    "  user #{}: {:?} -> username {:?}",
                    r.source_id, r.original, r.username
                );
                if let Some(e) = &r.email {
                    let _ = write!(s, ", email {e:?} (log in with the original string)");
                }
                let _ = writeln!(s, "  [{}]", r.reason);
            }
        }

        if !self.formats.is_empty() {
            let f: Vec<String> = self
                .formats
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect();
            let _ = writeln!(s, "\nImage formats in the source: {}", f.join(", "));
            let lossy: usize = self
                .formats
                .iter()
                .filter(|(k, _)| !matches!(k.as_str(), "png" | "svg" | "svgbw"))
                .map(|(_, v)| v)
                .sum();
            if lossy > 0 {
                let _ = writeln!(
                    s,
                    "  {lossy} code(s) use jpg/gif/eps/unknown and will render as PNG."
                );
            }
        }

        if !self.static_codes.is_empty() {
            let f: Vec<String> = self
                .static_fidelity_counts()
                .iter()
                .map(|(k, v)| format!("{k}: {v}"))
                .collect();
            let _ = writeln!(s, "\nStatic payload recovery: {}", f.join(", "));
            let mut by_type: BTreeMap<&str, usize> = BTreeMap::new();
            for c in &self.static_codes {
                *by_type.entry(c.original_type.as_str()).or_insert(0) += 1;
            }
            let t: Vec<String> = by_type.iter().map(|(k, v)| format!("{k}: {v}")).collect();
            let _ = writeln!(s, "  original types: {}", t.join(", "));
        }

        let mut groups: BTreeMap<(Severity, Entity, IssueKind), Vec<&Issue>> = BTreeMap::new();
        for i in &self.issues {
            groups
                .entry((i.severity, i.entity, i.kind))
                .or_default()
                .push(i);
        }
        for sev in [Severity::Skipped, Severity::Warning] {
            let part: Vec<_> = groups.iter().filter(|((sv, _, _), _)| *sv == sev).collect();
            if part.is_empty() {
                continue;
            }
            let title = match sev {
                Severity::Skipped => "SKIPPED (not imported)",
                Severity::Warning => "WARNINGS (imported, but check)",
            };
            let _ = writeln!(s, "\n{title}:");
            for ((_, ent, kind), items) in part {
                let mut ids: Vec<String> = Vec::new();
                for i in items.iter() {
                    let id = i.source_id.map_or("-".into(), |x| format!("#{x}"));
                    if !ids.contains(&id) {
                        ids.push(id);
                    }
                }
                let _ = writeln!(
                    s,
                    "  {} {}: {} issue(s), source ids: {}",
                    ent.label(),
                    kind.name(),
                    items.len(),
                    ids.join(" ")
                );
                let _ = writeln!(s, "      e.g. {}", items[0].message);
            }
        }
        if self.issues.is_empty() {
            let _ = writeln!(s, "\nNo warnings.");
        }
        if self.strict_violation() {
            let _ = writeln!(
                s,
                "\nSTRICT: {} row(s) would be skipped, so nothing is imported.",
                self.total_skipped()
            );
        }
        s
    }
}
