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
        _epoch: i64,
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
        let sql = format!("SELECT score FROM persona_reviews WHERE {predicate} AND origin_ticket_id=?2 AND ?3 IS NOT NULL");
        let mut stmt = self.db.prepare(&sql).map_err(|e| e.to_string())?;
        let mut next = Contribution::default();
        for score in stmt
            .query_map(
                params![id, ticket, 0, marker_ts, marker_store, marker_seq],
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
        let mut prior=self.db.prepare("SELECT coins,reviewed,first_pass,c0,c1,c2,c3,c4,c5 FROM persona_honor_ticket_stats WHERE persona_id=?1 AND origin_ticket_id=?2").map_err(|e|e.to_string())?;
        let rows = prior
            .query_map(params![id, ticket], |r| {
                Ok(Contribution {
                    coins: r.get(0)?,
                    reviewed: r.get(1)?,
                    first_pass: r.get(2)?,
                    marks: [
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ],
                })
            })
            .map_err(|e| e.to_string())?;
        let mut old = Contribution::default();
        for row in rows {
            let row = row.map_err(|e| e.to_string())?;
            old.coins = old
                .coins
                .checked_add(row.coins)
                .ok_or("legacy ticket contribution overflow")?;
            old.reviewed += row.reviewed;
            old.first_pass += row.first_pass;
            for (i, n) in row.marks.iter().enumerate() {
                old.marks[i] += n;
            }
        }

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
        self.db.execute("DELETE FROM persona_honor_ticket_stats WHERE persona_id=?1 AND origin_ticket_id=?2 AND attempt_epoch<>0",params![id,ticket]).map_err(|e|e.to_string())?;
        self.db.execute("INSERT INTO persona_honor_ticket_stats VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12) ON CONFLICT(persona_id,origin_ticket_id,attempt_epoch) DO UPDATE SET coins=excluded.coins,reviewed=excluded.reviewed,first_pass=excluded.first_pass,c0=excluded.c0,c1=excluded.c1,c2=excluded.c2,c3=excluded.c3,c4=excluded.c4,c5=excluded.c5",params![id,ticket,0,next.coins,next.reviewed,next.first_pass,next.marks[0],next.marks[1],next.marks[2],next.marks[3],next.marks[4],next.marks[5]]).map_err(|e|e.to_string())?;
        self.refresh_honor_latest_review(id)
    }

    /// Score reports the latest formal observation, independently of earned credit.
    pub(crate) fn refresh_honor_latest_review(&self, id: &str) -> Result<(), String> {
        let supervisor: bool = self
            .db
            .query_row(
                "SELECT role_tier='supervisor' FROM personas WHERE persona_id=?1",
                [id],
                |r| r.get(0),
            )
            .map_err(|e| e.to_string())?;
        let marker:(i64,String,i64)=self.db.query_row("SELECT ts_ms,origin_store_id,origin_seq FROM persona_whammy_markers WHERE persona_root_id=?1",[id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional().map_err(|e|e.to_string())?.unwrap_or((0,String::new(),0));
        let sql = if supervisor {
            "SELECT score FROM persona_review_candidates WHERE supervisor_id=?1 AND (ts_ms,origin_store_id,origin_seq)>(?2,?3,?4) ORDER BY ts_ms DESC,origin_store_id DESC,origin_seq DESC,review_uid DESC LIMIT 1"
        } else {
            "SELECT score FROM persona_review_candidates WHERE target_root_id=?1 AND ?2 IS NOT NULL AND ?3 IS NOT NULL AND ?4 IS NOT NULL ORDER BY ts_ms DESC,origin_store_id DESC,origin_seq DESC,review_uid DESC LIMIT 1"
        };
        let score: Option<i64> = self
            .db
            .query_row(sql, params![id, marker.0, marker.1, marker.2], |r| r.get(0))
            .optional()
            .map_err(|e| e.to_string())?;
        self.db.execute("UPDATE personas SET last_review_score=?2 WHERE persona_id=?1 AND last_review_score IS NOT ?2",params![id,score]).map_err(|e|e.to_string())?;
        Ok(())
    }

    /// Governance may affect this persona's entire history; unrelated roots remain untouched.
    pub(crate) fn refresh_honor_persona(&self, id: &str) -> Result<(), String> {
        let mut stmt=self.db.prepare("SELECT origin_ticket_id,0 FROM persona_reviews WHERE target_root_id=?1 UNION SELECT origin_ticket_id,0 FROM persona_reviews WHERE supervisor_id=?1 UNION SELECT origin_ticket_id,0 FROM persona_honor_ticket_stats WHERE persona_id=?1").map_err(|e|e.to_string())?;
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
