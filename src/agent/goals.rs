//! Goals with milestones (GhostFuse domain `Goal`). Active goals are shown to
//! the agent with every request so its work can serve them.

use anyhow::{bail, Result};
use rusqlite::{params, OptionalExtension};

use super::db::Db;
use super::text::unix_ms;

#[derive(Debug, Clone)]
pub struct Goal {
    pub id: String,
    pub title: String,
    pub description: String,
    pub status: String,
    pub milestones: Vec<(String, bool)>,
}

fn check(field: &str, s: &str, max: usize) -> Result<()> {
    let n = s.trim().chars().count();
    if n == 0 || n > max {
        bail!("{field} must be 1-{max} characters");
    }
    Ok(())
}

pub fn add(db: &Db, title: &str, description: &str, milestones: &[String]) -> Result<Goal> {
    check("title", title, 160)?;
    if description.chars().count() > 4000 {
        bail!("description is limited to 4000 characters");
    }
    if milestones.len() > 20 {
        bail!("at most 20 milestones");
    }
    for m in milestones {
        check("milestone", m, 200)?;
    }
    let id = uuid::Uuid::new_v4().to_string();
    db.with(|c| {
        let tx = c.transaction()?;
        tx.execute(
            "INSERT INTO goals (id, title, description, status, created_at) VALUES (?1, ?2, ?3, 'active', ?4)",
            params![id, title.trim(), description.trim(), unix_ms()],
        )?;
        for (i, m) in milestones.iter().enumerate() {
            tx.execute("INSERT INTO milestones (goal_id, idx, title) VALUES (?1, ?2, ?3)", params![id, i as i64, m.trim()])?;
        }
        tx.commit()?;
        Ok(())
    })?;
    get(db, &id)?.ok_or_else(|| anyhow::anyhow!("goal vanished"))
}

pub fn get(db: &Db, id_prefix: &str) -> Result<Option<Goal>> {
    let prefix = id_prefix.trim();
    db.with(|c| {
        let ids: Vec<String> = {
            let mut st = c.prepare("SELECT id FROM goals WHERE id LIKE ?1")?;
            let rows = st.query_map([format!("{prefix}%")], |r| r.get(0))?;
            rows.filter_map(|r| r.ok()).collect()
        };
        let id = match ids.as_slice() {
            [] => return Ok(None),
            [one] => one.clone(),
            _ => bail!(
                "{} goals start with {prefix:?}; give more characters",
                ids.len()
            ),
        };
        let goal = c
            .query_row(
                "SELECT id, title, description, status FROM goals WHERE id = ?1",
                [&id],
                |r| {
                    Ok(Goal {
                        id: r.get(0)?,
                        title: r.get(1)?,
                        description: r.get(2)?,
                        status: r.get(3)?,
                        milestones: vec![],
                    })
                },
            )
            .optional()?;
        let Some(mut goal) = goal else {
            return Ok(None);
        };
        let mut st =
            c.prepare("SELECT title, done FROM milestones WHERE goal_id = ?1 ORDER BY idx")?;
        goal.milestones = st
            .query_map([&id], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? != 0)))?
            .filter_map(|r| r.ok())
            .collect();
        Ok(Some(goal))
    })
}

pub fn list(db: &Db, include_done: bool) -> Result<Vec<Goal>> {
    let ids: Vec<String> = db.with(|c| {
        let sql = if include_done {
            "SELECT id FROM goals ORDER BY created_at"
        } else {
            "SELECT id FROM goals WHERE status = 'active' ORDER BY created_at"
        };
        let mut st = c.prepare(sql)?;
        let rows = st.query_map([], |r| r.get(0))?;
        Ok(rows.filter_map(|r| r.ok()).collect())
    })?;
    ids.iter()
        .filter_map(|id| get(db, id).transpose())
        .collect()
}

/// Tick a milestone (1-based) and/or change the goal's status.
pub fn update(
    db: &Db,
    id_prefix: &str,
    milestone: Option<usize>,
    done: bool,
    status: Option<&str>,
) -> Result<Goal> {
    let goal = get(db, id_prefix)?.ok_or_else(|| anyhow::anyhow!("no goal with that id"))?;
    if let Some(s) = status {
        if !["active", "paused", "completed"].contains(&s) {
            bail!("status must be active, paused or completed");
        }
    }
    db.with(|c| {
        if let Some(m) = milestone {
            if m == 0 || m > goal.milestones.len() {
                bail!("milestone must be 1-{}", goal.milestones.len());
            }
            c.execute(
                "UPDATE milestones SET done = ?3 WHERE goal_id = ?1 AND idx = ?2",
                params![goal.id, (m - 1) as i64, done as i64],
            )?;
        }
        if let Some(s) = status {
            c.execute(
                "UPDATE goals SET status = ?2 WHERE id = ?1",
                params![goal.id, s],
            )?;
        }
        Ok(())
    })?;
    get(db, &goal.id)?.ok_or_else(|| anyhow::anyhow!("goal vanished"))
}

pub fn render(g: &Goal) -> String {
    let done = g.milestones.iter().filter(|m| m.1).count();
    let mut s = format!(
        "{} | {} | {} | {done}/{} milestones",
        &g.id[..8],
        g.status,
        g.title,
        g.milestones.len()
    );
    if !g.description.is_empty() {
        s.push_str(&format!("\n   {}", g.description));
    }
    for (i, (t, d)) in g.milestones.iter().enumerate() {
        s.push_str(&format!(
            "\n   {}. [{}] {t}",
            i + 1,
            if *d { "x" } else { " " }
        ));
    }
    s
}

pub fn context_block(db: &Db) -> Result<String> {
    let active = list(db, false)?;
    if active.is_empty() {
        return Ok(String::new());
    }
    let mut s = String::from("## The user's active goals\n");
    for g in active.iter().take(6) {
        let next = g
            .milestones
            .iter()
            .find(|m| !m.1)
            .map(|m| format!(" (next: {})", m.0))
            .unwrap_or_default();
        s.push_str(&format!("- {}{next}\n", g.title));
    }
    Ok(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn goal_lifecycle() {
        let db = Db::in_memory().unwrap();
        assert!(add(&db, "", "", &[]).is_err());
        let g = add(
            &db,
            "Ship Ghost 1.0",
            "native release",
            &["Pass selftest".into(), "Build installer".into()],
        )
        .unwrap();
        assert!(context_block(&db).unwrap().contains("next: Pass selftest"));
        let g = update(&db, &g.id[..8], Some(1), true, None).unwrap();
        assert!(g.milestones[0].1);
        assert!(context_block(&db)
            .unwrap()
            .contains("next: Build installer"));
        assert!(update(&db, &g.id, Some(9), true, None).is_err());
        update(&db, &g.id, None, false, Some("completed")).unwrap();
        assert!(context_block(&db).unwrap().is_empty());
        assert_eq!(list(&db, true).unwrap().len(), 1);
    }
}
