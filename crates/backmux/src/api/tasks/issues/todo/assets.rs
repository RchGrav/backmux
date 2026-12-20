//! Project media survives workspace cleanup. Clients send bounded chunks,
//! never a server-side path or a credential.
use super::*;
use base64::prelude::*;

pub(super) const SCHEMA: &str = "
CREATE TABLE IF NOT EXISTS todo_assets(
 asset TEXT PRIMARY KEY,issue INTEGER NOT NULL REFERENCES issues(id),name TEXT NOT NULL,
 media TEXT NOT NULL,size INTEGER NOT NULL,received INTEGER NOT NULL DEFAULT 0);
CREATE TABLE IF NOT EXISTS todo_chunks(
 asset TEXT NOT NULL REFERENCES todo_assets(asset),offset INTEGER NOT NULL,
 content BLOB NOT NULL,PRIMARY KEY(asset,offset));";

impl Journal {
    pub(super) fn upload(&self, x: &Value) -> Result<Value> {
        let id = x["id"].as_i64().unwrap();
        if !self.ticket(id)? {
            return Err(invalid("Select a Todo ticket."));
        }
        if let Some(key) = x["asset"].as_str() {
            let pos = x["offset"]
                .as_i64()
                .ok_or_else(|| invalid("Supply the next byte offset."))?;
            let bytes = BASE64_STANDARD
                .decode(x["content"].as_str().unwrap_or_default())
                .map_err(|_| invalid("Supply a base64 media chunk."))?;
            if bytes.is_empty() {
                return Err(invalid("Empty media chunk."));
            }
            let end = pos
                .checked_add(bytes.len() as i64)
                .ok_or_else(|| invalid("Invalid byte offset."))?;
            let done:bool=self.db.query_row("UPDATE todo_assets SET received=?1 WHERE asset=?2 AND issue=?3 AND received=?4 AND size>=?1 RETURNING received=size",
                params![end,key,id,pos],|r|r.get(0)).map_err(|_|invalid("Check the asset, offset and declared size."))?;
            self.db
                .execute(
                    "INSERT INTO todo_chunks VALUES(?,?,?)",
                    params![key, pos, bytes],
                )
                .map_err(failure)?;
            return Ok(
                json!({"asset":key,"offset":end,"complete":done,"assetUrl":format!("backmux://todo/{id}/assets/{key}")}),
            );
        }
        let Some((name, media, size)) = x["name"]
            .as_str()
            .zip(x["media_type"].as_str())
            .zip(x["size"].as_i64())
            .map(|((n, m), s)| (n, m, s))
        else {
            return Err(invalid(
                "Supply name, media_type and size to begin a media upload.",
            ));
        };
        let key = format!("{:032x}", rand::random::<u128>());
        self.db
            .execute(
                "INSERT INTO todo_assets(asset,issue,name,media,size) VALUES(?,?,?,?,?)",
                params![key, id, name, media, size],
            )
            .map_err(failure)?;
        Ok(
            json!({"asset":key,"assetUrl":format!("backmux://todo/{id}/assets/{key}"),"offset":0,"complete":false}),
        )
    }
    pub(super) fn asset(&self, x: &Value) -> Result<Value> {
        let pos = x["offset"].as_i64().unwrap_or(0);
        self.db.query_row("SELECT name,media,size,content FROM todo_assets JOIN todo_chunks USING(asset)
        WHERE issue=? AND asset=? AND offset=? AND received=size",params![x["id"].as_i64(),x["asset"].as_str(),pos],|r|{
            let bytes=r.get::<_,Vec<u8>>(3)?;
            let next=pos+bytes.len() as i64;
            let size=r.get::<_,i64>(2)?;
            Ok(json!({"name":r.get::<_,String>(0)?,"media_type":r.get::<_,String>(1)?,"size":size,
                "content":BASE64_STANDARD.encode(bytes),"next":(next<size).then_some(next)}))
        }).map_err(|_|invalid("Check the completed asset, ticket and chunk offset."))
    }
}
