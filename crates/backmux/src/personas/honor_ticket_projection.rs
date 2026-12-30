//! Updates only one affected ticket contribution and its retained persona totals.
use super::store::PersonaStore;
use rusqlite::{params, OptionalExtension};

#[derive(Clone, Default)]
struct Contribution {
    coins: i64,
    reviewed: i64,
    first_pass: i64,
    marks: [i64; 6],
}

impl PersonaStore {
    pub(crate) fn refresh_honor_ticket(
        &self,
        id: &str,
        ticket: &str,
        epoch: i64,
    ) -> Result<(), String> {
        let supervisor: bool = self
            .db
            .query_row(
                "SELECT role_tier='supervisor' FROM personas WHERE persona_id=?1",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let (marker_ts,marker_store,marker_seq): (i64,String,i64) = self.db.query_row("SELECT ts_ms,origin_store_id,origin_seq FROM persona_whammy_markers WHERE persona_root_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?.unwrap_or((0,String::new(),0));
        let predicate = if supervisor {
            "supervisor_id=?1 AND (ts_ms,origin_store_id,origin_seq)>(?4,?5,?6)"
        } else {
            "target_root_id=?1 AND ?4 IS NOT NULL AND ?5 IS NOT NULL AND ?6 IS NOT NULL"
        };
        let sql = format!("SELECT score FROM persona_reviews WHERE {predicate} AND origin_ticket_id=?2 AND attempt_epoch=?3");
        let mut stmt = self.db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut next = Contribution::default();
        for score in stmt
            .query_map(
                params![id, ticket, epoch, marker_ts, marker_store, marker_seq],
                |r| r.get::<_, usize>(0),
            )
            .map_err(|e| e.to_string())?
        {
            let score = score.map_err(|e| e.to_string())?;
            next.coins = next
                .coins
                .checked_add([-5, -4, -2, 2, 10, 26][score])
                .ok_or("honor total overflow")?;
            next.marks[score] += 1;
            next.reviewed = 1;
        }
        next.first_pass = i64::from(next.reviewed == 1 && next.marks[..3].iter().all(|n| *n == 0));
        let old = self.db.query_row("SELECT coins,reviewed,first_pass,c0,c1,c2,c3,c4,c5 FROM persona_honor_ticket_stats WHERE persona_id=?1 AND origin_ticket_id=?2 AND attempt_epoch=?3",params![id,ticket,epoch],|r|Ok(Contribution{coins:r.get(0)?,reviewed:r.get(1)?,first_pass:r.get(2)?,marks:[r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?]})).optional().map_err(|e|e.to_string())?.unwrap_or_default();
        let (coins,evaluated,first,mut marks): (i64,i64,i64,[i64;6]) = self.db.query_row("SELECT total_coins,evaluated_tickets,first_pass_tickets,mark_count_0,mark_count_1,mark_count_2,mark_count_3,mark_count_4,mark_count_5 FROM personas WHERE persona_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,[r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?,r.get(7)?,r.get(8)?]))).map_err(|e|e.to_string())?;
        let checked = |base: i64, before: i64, after: i64| {
            base.checked_sub(before)
                .and_then(|v| v.checked_add(after))
                .ok_or_else(|| "honor aggregate overflow".to_string())
        };
        for (i, mark) in marks.iter_mut().enumerate() {
            *mark = checked(*mark, old.marks[i], next.marks[i])?;
        }
        self.db.execute("UPDATE personas SET total_coins=?2,evaluated_tickets=?3,first_pass_tickets=?4,mark_count_0=?5,mark_count_1=?6,mark_count_2=?7,mark_count_3=?8,mark_count_4=?9,mark_count_5=?10 WHERE persona_id=?1",params![id,checked(coins,old.coins,next.coins)?,checked(evaluated,old.reviewed,next.reviewed)?,checked(first,old.first_pass,next.first_pass)?,marks[0],marks[1],marks[2],marks[3],marks[4],marks[5]]).map_err(|e|e.to_string())?;
        self.db.execute("INSERT INTO persona_honor_ticket_stats VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(persona_id,origin_ticket_id,attempt_epoch) DO UPDATE SET coins=excluded.coins,reviewed=excluded.reviewed,first_pass=excluded.first_pass,c0=excluded.c0,c1=excluded.c1,c2=excluded.c2,c3=excluded.c3,c4=excluded.c4,c5=excluded.c5",params![id,ticket,epoch,next.coins,next.reviewed,next.first_pass,next.marks[0],next.marks[1],next.marks[2],next.marks[3],next.marks[4],next.marks[5]]).map_err(|e|e.to_string())?;
        let recent = if supervisor {
            "SELECT score FROM persona_reviews WHERE supervisor_id=?1 AND (ts_ms,origin_store_id,origin_seq)>(?2,?3,?4) ORDER BY ts_ms DESC,origin_store_id DESC,origin_seq DESC LIMIT 1"
        } else {
            "SELECT score FROM persona_reviews WHERE target_root_id=?1 AND ?2 IS NOT NULL AND ?3 IS NOT NULL AND ?4 IS NOT NULL ORDER BY ts_ms DESC,origin_store_id DESC,origin_seq DESC LIMIT 1"
        };
        let score: Option<i64> = self
            .db
            .query_row(
                recent,
                params![id, marker_ts, marker_store, marker_seq],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| e.to_string())?;
        self.db
            .execute(
                "UPDATE personas SET last_review_score=?2 WHERE persona_id=?1",
                params![id, score],
            )
            .map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Governance may affect this persona's entire history; unrelated roots remain untouched.
    pub(crate) fn refresh_honor_persona(&self, id: &str) -> Result<(), String> {
        let mut stmt=self.db.prepare("SELECT origin_ticket_id,attempt_epoch FROM persona_reviews WHERE target_root_id=?1 UNION SELECT origin_ticket_id,attempt_epoch FROM persona_reviews WHERE supervisor_id=?1 UNION SELECT origin_ticket_id,attempt_epoch FROM persona_honor_ticket_stats WHERE persona_id=?1").map_err(|e|e.to_string())?;
        let keys = stmt
            .query_map([id], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        for (ticket, epoch) in keys {
            self.refresh_honor_ticket(id, &ticket, epoch)?;
        }
        Ok(())
    }
}
