//! Copy only JSON values across the application boundary. Monty objects
//! can share references and contain cycles, so bound the expanded tree.
use monty_types::{CallArgs, MontyObject as Object, ObjectRef};
use serde_json::{Number, Value};

pub(super) fn python(value: Value) -> Object {
    match value {
        Value::Null => Object::none(),
        Value::Bool(b) => Object::bool(b),
        Value::String(s) => Object::string(s),
        Value::Number(n) => {
            if let Some(i) = n.as_i64() {
                Object::int(i)
            } else if let Some(i) = n.as_u64() {
                Object::bigint(i.into())
            } else {
                Object::float(n.as_f64().unwrap())
            }
        }
        Value::Array(items) => Object::list(items.into_iter().map(python)),
        Value::Object(items) => Object::dict(
            items
                .into_iter()
                .map(|(k, v)| (Object::string(k), python(v))),
        ),
    }
}

pub(super) fn arguments(args: &CallArgs) -> Result<Value, String> {
    if args.args().len() != 0 {
        return Err("Pass Backmux arguments by name.".into());
    }
    Budget::new().pairs(args.kwargs(), 0)
}

pub(super) fn result(obj: &Object) -> Result<Value, String> {
    Budget::new().value(obj.as_ref(), 0)
}

struct Budget(usize);
impl Budget {
    fn new() -> Self {
        Self(4 * 1024 * 1024)
    }
    fn charge(&mut self, n: usize) -> Result<(), String> {
        self.0 = self
            .0
            .checked_sub(n)
            .ok_or("The expanded script value exceeds the result limit.")?;
        Ok(())
    }
    fn pairs<'a>(
        &mut self,
        items: impl IntoIterator<Item = (ObjectRef<'a>, ObjectRef<'a>)>,
        depth: usize,
    ) -> Result<Value, String> {
        let mut map = serde_json::Map::new();
        for (k, v) in items {
            let key = k
                .as_str()
                .ok_or("Use string keys in script dictionaries.")?;
            self.charge(key.len())?;
            map.insert(key.to_owned(), self.value(v, depth + 1)?);
        }
        Ok(Value::Object(map))
    }
    fn value(&mut self, obj: ObjectRef<'_>, depth: usize) -> Result<Value, String> {
        if depth > 48 {
            return Err("Script values must be acyclic and at most 48 levels deep.".into());
        }
        self.charge(16)?;
        match obj.type_name() {
            "NoneType" => Ok(Value::Null),
            "bool" => Ok(Value::Bool(obj.as_bool().unwrap())),
            "str" => {
                let s = obj.as_str().unwrap();
                self.charge(s.len())?;
                Ok(Value::String(s.into()))
            }
            "int" => obj
                .as_int()
                .map(Value::from)
                .or_else(|| obj.to_string().parse::<u64>().ok().map(Value::from))
                .ok_or_else(|| "Use an integer that fits in 64 bits.".into()),
            "float" => obj
                .as_float()
                .and_then(Number::from_f64)
                .map(Value::Number)
                .ok_or_else(|| "Use a finite number.".into()),
            "list" | "tuple" => obj
                .items()
                .unwrap()
                .into_iter()
                .map(|v| self.value(v, depth + 1))
                .collect::<Result<Vec<_>, _>>()
                .map(Value::Array),
            "dict" => self.pairs(obj.pairs().unwrap(), depth),
            other => Err(format!("Cannot return a {other} as JSON.")),
        }
    }
}
