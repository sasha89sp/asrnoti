use crate::config::JoplinImportStrategy;
use crate::models::{Note, SyncState};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeOutcome {
    KeepLocal,
    AcceptRemote(Note),
    Conflict { local: Note, remote: Note },
}

/// Deterministic rev/seq merge logic for bidirectional WebDAV synchronization.
pub fn merge_notes(local: &Note, remote: &Note) -> MergeOutcome {
    if local.rev == remote.rev && local.seq == remote.seq {
        return MergeOutcome::KeepLocal;
    }

    if remote.rev > local.rev && local.sync_state == SyncState::Synced {
        let mut accepted = remote.clone();
        accepted.sync_state = SyncState::Synced;
        accepted.is_conflict = false;
        return MergeOutcome::AcceptRemote(accepted);
    }

    if local.rev > remote.rev && remote.seq <= local.seq {
        return MergeOutcome::KeepLocal;
    }

    if local.body_smart == remote.body_smart
        && local.title == remote.title
        && local.folder_id == remote.folder_id
        && local.is_trashed == remote.is_trashed
    {
        let mut resolved = local.clone();
        resolved.rev = local.rev.max(remote.rev);
        resolved.seq = local.seq.max(remote.seq);
        resolved.sync_state = SyncState::Synced;
        resolved.is_conflict = false;
        return MergeOutcome::AcceptRemote(resolved);
    }

    let mut flagged_local = local.clone();
    flagged_local.is_conflict = true;
    flagged_local.sync_state = SyncState::Conflict;
    MergeOutcome::Conflict {
        local: flagged_local,
        remote: remote.clone(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImportAction {
    InsertNew,
    OverwriteExisting,
    SkipDuplicate,
    InsertInSeparateFolder,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ImportReport {
    pub inserted: usize,
    pub updated: usize,
    pub skipped: usize,
    pub folders_created: usize,
    pub resources_imported: usize,
}

/// Decides how an incoming Joplin note should be imported relative to an existing local note.
pub fn plan_joplin_import(
    strategy: JoplinImportStrategy,
    existing: Option<&Note>,
    incoming: &Note,
) -> ImportAction {
    match existing {
        None => match strategy {
            JoplinImportStrategy::SeparateFolder => ImportAction::InsertInSeparateFolder,
            _ => ImportAction::InsertNew,
        },
        Some(local) => match strategy {
            JoplinImportStrategy::SkipExisting => ImportAction::SkipDuplicate,
            JoplinImportStrategy::UpdateIfNewer => {
                if incoming.user_updated_time > local.user_updated_time {
                    ImportAction::OverwriteExisting
                } else {
                    ImportAction::SkipDuplicate
                }
            }
            JoplinImportStrategy::SeparateFolder => ImportAction::InsertInSeparateFolder,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_conflict_when_both_sides_diverged() {
        let mut local = Note::new_text("f1", "Заметка", false);
        local.body_smart = "Версия Windows".into();
        local.rev = 10;
        local.seq = 12;
        local.sync_state = SyncState::PendingUpload;

        let mut remote = local.clone();
        remote.body_smart = "Версия Android".into();
        remote.rev = 11;
        remote.seq = 11;

        assert!(matches!(
            merge_notes(&local, &remote),
            MergeOutcome::Conflict { .. }
        ));
    }
}
