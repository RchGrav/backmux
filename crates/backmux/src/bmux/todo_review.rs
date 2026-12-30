//! Formal review and operator acceptance arguments.
use super::*;

pub(super) fn parse(op: &str, args: impl Iterator<Item = impl AsRef<str>>) -> Result<Request> {
    let mut words = args.map(|s| s.as_ref().to_owned());
    let id: i64 = words
        .next()
        .ok_or("Supply the ticket number.")?
        .parse()
        .map_err(|_| "Supply a positive ticket number.")?;
    let mut params = json!({"id":id});
    if op != "review" {
        params["action"] = json!(op);
    }
    while let Some(opt) = words.next() {
        let key = match opt.as_str() {
            "--score" => "review_score",
            "--note" => "note",
            "--submission-rev" => "submission_rev",
            "--reviewer" => "reviewer",
            "--invalidates-review" => "invalidates_review_uid",
            _ => return Err(format!("Unknown review option {opt}.")),
        };
        let val = words
            .next()
            .ok_or_else(|| format!("Supply a value for {opt}."))?;
        if params.get(key).is_some() {
            return Err(format!("Specify {opt} only once."));
        }
        params[key] = if key == "review_score" {
            let score = val
                .parse::<u8>()
                .ok()
                .filter(|v| *v <= 5)
                .ok_or("Score must be from 0 through 5.")?;
            json!(score)
        } else {
            json!(val)
        };
    }
    if op == "review" && (params.get("review_score").is_none() || params.get("note").is_none()) {
        return Err("Supply --score and --note for a formal review.".into());
    }
    Ok(Request {
        method: if op == "review" {
            "todo.review"
        } else {
            "todo.update"
        }
        .into(),
        params,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_arguments_are_typed_and_score_is_bounded() {
        let r = parse(
            "review",
            [
                "12",
                "--score",
                "5",
                "--note",
                "Verified parser and failure paths",
                "--submission-rev",
                "abc123",
            ]
            .into_iter(),
        )
        .unwrap();
        assert_eq!(r.method, "todo.review");
        assert_eq!(r.params["review_score"], 5);
        assert_eq!(r.params["submission_rev"], "abc123");
        assert!(parse(
            "review",
            ["12", "--score", "6", "--note", "bad"].into_iter()
        )
        .is_err());
        assert!(parse("review", ["12", "--score", "4"].into_iter()).is_err());
    }
}
