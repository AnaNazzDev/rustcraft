//! Définitions d'objets (`assets/<ns>/items/<id>.json`, 1.21.4+) évaluées pour une pile
//! donnée : `select`, `condition`, `range_dispatch`, `composite`, teintes
//! `custom_model_data`… Le résultat est la liste des modèles à superposer.

use serde_json::Value;

/// Ce qu'on sait de l'objet au moment de choisir son modèle.
#[derive(Clone, Debug, Default)]
pub struct Ctx {
    pub floats: Vec<f32>,
    pub flags: Vec<bool>,
    pub strings: Vec<String>,
    pub colors: Vec<u32>,
    /// Composant `minecraft:custom_data` converti en JSON.
    pub custom_data: Value,
    /// Case sélectionnée du hotbar.
    pub selected: bool,
    /// Objet tenu sous le pointeur dans un inventaire.
    pub carried: bool,
    /// Contexte d'affichage (`display_context`) ; vide = « gui ».
    pub display: &'static str,
}

/// Un modèle à dessiner, avec ses teintes par calque (RGB).
pub type Layer = (String, Vec<Option<u32>>);

fn ty(v: &Value) -> &str {
    v.get("type").and_then(|t| t.as_str()).unwrap_or("").trim_start_matches("minecraft:")
}

fn prop(v: &Value) -> &str {
    v.get("property").and_then(|t| t.as_str()).unwrap_or("").trim_start_matches("minecraft:")
}

fn index(v: &Value) -> usize {
    v.get("index").and_then(|i| i.as_u64()).unwrap_or(0) as usize
}

/// Couleur JSON : entier 0xRRGGBB ou [r, g, b] en 0..1.
pub fn color(v: &Value) -> Option<u32> {
    if let Some(i) = v.as_i64() {
        return Some(i as u32 & 0xFFFFFF);
    }
    let a = v.as_array()?;
    let c = |i: usize| (a.get(i).and_then(|x| x.as_f64()).unwrap_or(0.0).clamp(0.0, 1.0) * 255.0).round() as u32;
    Some(c(0) << 16 | c(1) << 8 | c(2))
}

fn tint(t: &Value, ctx: &Ctx) -> Option<u32> {
    let default = t.get("default").and_then(color);
    match ty(t) {
        "constant" => t.get("value").and_then(color),
        "custom_model_data" => ctx.colors.get(index(t)).copied().or(default).or(Some(0xFFFFFF)),
        "grass" => Some(0x91BD59),
        "foliage" => Some(0x77AB2F),
        _ => default.or(Some(0xFFFFFF)),
    }
}

/// Évalue une définition (le contenu de `"model"`) et ajoute les modèles obtenus à `out`.
pub fn resolve(v: &Value, ctx: &Ctx, out: &mut Vec<Layer>) {
    match ty(v) {
        "model" => {
            if let Some(m) = v.get("model").and_then(|m| m.as_str()) {
                let tints = v.get("tints").and_then(|t| t.as_array()).map(|a| a.iter().map(|t| tint(t, ctx)).collect()).unwrap_or_default();
                out.push((m.to_string(), tints));
            }
        }
        "composite" => {
            for m in v.get("models").and_then(|m| m.as_array()).into_iter().flatten() {
                resolve(m, ctx, out);
            }
        }
        "condition" => {
            let b = match prop(v) {
                "custom_model_data" => ctx.flags.get(index(v)).copied().unwrap_or(false),
                "selected" => ctx.selected,
                "carried" => ctx.carried,
                "component" => {
                    let pred = v.get("predicate").and_then(|p| p.as_str()).unwrap_or("").trim_start_matches("minecraft:");
                    pred == "custom_data" && v.get("value").is_some_and(|want| custom_data_matches(want, &ctx.custom_data))
                }
                _ => false,
            };
            if let Some(next) = v.get(if b { "on_true" } else { "on_false" }) {
                resolve(next, ctx, out);
            }
        }
        "select" => {
            let value: Option<String> = match prop(v) {
                "display_context" => Some(if ctx.display.is_empty() { "gui" } else { ctx.display }.into()),
                "custom_model_data" => ctx.strings.get(index(v)).cloned(),
                _ => None,
            };
            let case = value.as_ref().and_then(|val| {
                v.get("cases")?.as_array()?.iter().find(|c| match c.get("when") {
                    Some(Value::String(w)) => w.trim_start_matches("minecraft:") == val,
                    Some(Value::Array(a)) => a.iter().any(|w| w.as_str().is_some_and(|w| w.trim_start_matches("minecraft:") == val)),
                    _ => false,
                })
            });
            match case.and_then(|c| c.get("model")).or(v.get("fallback")) {
                Some(m) => resolve(m, ctx, out),
                None => {}
            }
        }
        "range_dispatch" => {
            let scale = v.get("scale").and_then(|s| s.as_f64()).unwrap_or(1.0) as f32;
            let value = match prop(v) {
                "custom_model_data" => ctx.floats.get(index(v)).copied().unwrap_or(0.0),
                _ => 0.0,
            } * scale;
            let mut entries: Vec<(f32, &Value)> = v
                .get("entries")
                .and_then(|e| e.as_array())
                .into_iter()
                .flatten()
                .filter_map(|e| Some((e.get("threshold")?.as_f64()? as f32, e.get("model")?)))
                .collect();
            entries.sort_by(|a, b| a.0.total_cmp(&b.0));
            match entries.iter().rev().find(|(t, _)| *t <= value).map(|e| e.1).or(v.get("fallback")) {
                Some(m) => resolve(m, ctx, out),
                None => {}
            }
        }
        "special" => {
            if let Some(b) = v.get("base").and_then(|b| b.as_str()) {
                out.push((b.to_string(), Vec::new()));
            }
        }
        // empty, bundle/selected_item, inconnus : rien.
        _ => {}
    }
}

/// Le `value` d'un prédicat de composant (SNBT ou JSON) est-il contenu dans `data` ?
/// Même règle que NbtUtils.compareNbt : sous-ensemble pour les compounds, chaque
/// élément attendu présent quelque part pour les listes.
fn custom_data_matches(want: &Value, data: &Value) -> bool {
    let want = match want {
        Value::String(s) => match snbt(s) {
            Some(v) => v,
            None => return false,
        },
        v => v.clone(),
    };
    contains(&want, data)
}

fn contains(want: &Value, have: &Value) -> bool {
    match (want, have) {
        (Value::Object(w), Value::Object(h)) => w.iter().all(|(k, wv)| h.get(k).is_some_and(|hv| contains(wv, hv))),
        (Value::Array(w), Value::Array(h)) => w.iter().all(|wv| h.iter().any(|hv| contains(wv, hv))),
        (Value::Number(a), Value::Number(b)) => a.as_f64() == b.as_f64(),
        (Value::Bool(a), Value::Number(b)) => (*a as i64 as f64) == b.as_f64().unwrap_or(-1.0),
        (Value::Number(a), Value::Bool(b)) => a.as_f64() == Some(*b as i64 as f64),
        (a, b) => a == b,
    }
}

/// Petit lecteur SNBT : compounds, listes (et tableaux typés), chaînes entre guillemets
/// ou nues, nombres avec suffixe, booléens.
pub fn snbt(s: &str) -> Option<Value> {
    let mut p = Snbt { c: s.chars().collect(), i: 0 };
    let v = p.value()?;
    p.ws();
    (p.i == p.c.len()).then_some(v)
}

struct Snbt {
    c: Vec<char>,
    i: usize,
}

impl Snbt {
    fn ws(&mut self) {
        while self.c.get(self.i).is_some_and(|c| c.is_whitespace()) {
            self.i += 1;
        }
    }
    fn eat(&mut self, ch: char) -> bool {
        self.ws();
        if self.c.get(self.i) == Some(&ch) {
            self.i += 1;
            true
        } else {
            false
        }
    }
    fn value(&mut self) -> Option<Value> {
        self.ws();
        match *self.c.get(self.i)? {
            '{' => {
                self.i += 1;
                let mut m = serde_json::Map::new();
                if self.eat('}') {
                    return Some(Value::Object(m));
                }
                loop {
                    self.ws();
                    let k = self.string()?;
                    if !self.eat(':') {
                        return None;
                    }
                    let v = self.value()?;
                    m.insert(k, v);
                    if self.eat(',') {
                        continue;
                    }
                    return self.eat('}').then_some(Value::Object(m));
                }
            }
            '[' => {
                self.i += 1;
                // Tableaux typés [I; 1, 2]
                if matches!(self.c.get(self.i), Some('B' | 'I' | 'L')) && self.c.get(self.i + 1) == Some(&';') {
                    self.i += 2;
                }
                let mut a = Vec::new();
                if self.eat(']') {
                    return Some(Value::Array(a));
                }
                loop {
                    a.push(self.value()?);
                    if self.eat(',') {
                        continue;
                    }
                    return self.eat(']').then_some(Value::Array(a));
                }
            }
            _ => {
                let quoted = matches!(self.c.get(self.i), Some('"' | '\''));
                let s = self.string()?;
                if quoted {
                    return Some(Value::String(s));
                }
                match s.as_str() {
                    "true" => return Some(Value::Bool(true)),
                    "false" => return Some(Value::Bool(false)),
                    _ => {}
                }
                let num = s.trim_end_matches(|c: char| "bBsSlLfFdD".contains(c));
                if let Ok(n) = num.parse::<i64>() {
                    return Some(Value::from(n));
                }
                if let Ok(f) = num.parse::<f64>() {
                    return Some(Value::from(f));
                }
                Some(Value::String(s))
            }
        }
    }
    fn string(&mut self) -> Option<String> {
        self.ws();
        let q = *self.c.get(self.i)?;
        let mut out = String::new();
        if q == '"' || q == '\'' {
            self.i += 1;
            loop {
                let c = *self.c.get(self.i)?;
                self.i += 1;
                if c == '\\' {
                    out.push(*self.c.get(self.i)?);
                    self.i += 1;
                } else if c == q {
                    return Some(out);
                } else {
                    out.push(c);
                }
            }
        }
        while let Some(&c) = self.c.get(self.i) {
            if c.is_alphanumeric() || "_-.+:".contains(c) {
                out.push(c);
                self.i += 1;
            } else {
                break;
            }
        }
        (!out.is_empty()).then_some(out)
    }
}

/// NBT (simdnbt) → JSON, pour comparer avec les prédicats.
pub fn nbt_json(tag: &simdnbt::owned::NbtTag) -> Value {
    use simdnbt::owned::{NbtList, NbtTag};
    match tag {
        NbtTag::Byte(v) => Value::from(*v),
        NbtTag::Short(v) => Value::from(*v),
        NbtTag::Int(v) => Value::from(*v),
        NbtTag::Long(v) => Value::from(*v),
        NbtTag::Float(v) => Value::from(*v as f64),
        NbtTag::Double(v) => Value::from(*v),
        NbtTag::ByteArray(v) => Value::from(v.iter().map(|b| *b as i8 as i64).collect::<Vec<_>>()),
        NbtTag::String(s) => Value::String(s.to_str().into_owned()),
        NbtTag::IntArray(v) => Value::from(v.clone()),
        NbtTag::LongArray(v) => Value::from(v.clone()),
        NbtTag::Compound(c) => compound_json(c),
        NbtTag::List(l) => Value::Array(match l {
            NbtList::Empty => Vec::new(),
            NbtList::Byte(v) => v.iter().map(|x| Value::from(*x)).collect(),
            NbtList::Short(v) => v.iter().map(|x| Value::from(*x)).collect(),
            NbtList::Int(v) => v.iter().map(|x| Value::from(*x)).collect(),
            NbtList::Long(v) => v.iter().map(|x| Value::from(*x)).collect(),
            NbtList::Float(v) => v.iter().map(|x| Value::from(*x as f64)).collect(),
            NbtList::Double(v) => v.iter().map(|x| Value::from(*x)).collect(),
            NbtList::String(v) => v.iter().map(|x| Value::String(x.to_str().into_owned())).collect(),
            NbtList::Compound(v) => v.iter().map(compound_json).collect(),
            _ => Vec::new(),
        }),
    }
}

pub fn compound_json(c: &simdnbt::owned::NbtCompound) -> Value {
    Value::Object(c.iter().map(|(k, v)| (k.to_str().into_owned(), nbt_json(v))).collect())
}

/// Contexte d'une pile d'objets.
pub fn ctx(stack: &azalea_inventory::ItemStack, selected: bool, carried: bool) -> Ctx {
    use azalea_inventory::components::{CustomData, CustomModelData};
    let mut c = Ctx { selected, carried, ..Default::default() };
    if let Some(cmd) = stack.get_component::<CustomModelData>() {
        c.floats = cmd.floats.clone();
        c.flags = cmd.flags.clone();
        c.strings = cmd.strings.clone();
        c.colors = cmd.colors.iter().map(|x| *x as u32 & 0xFFFFFF).collect();
    }
    if let Some(d) = stack.component_patch().get::<CustomData>() {
        c.custom_data = Value::Object(d.nbt.iter().map(|(k, v)| (k.to_str().into_owned(), nbt_json(v))).collect());
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snbt_and_match() {
        let v = snbt(r#"{PublicBukkitValues: {"items:rarity": "common"}, n: 3b, l: [1, 2]}"#).unwrap();
        assert_eq!(v["PublicBukkitValues"]["items:rarity"], "common");
        assert_eq!(v["n"], 3);
        let data = serde_json::json!({"PublicBukkitValues": {"items:rarity": "common", "x": "y"}, "n": 3, "l": [2, 1, 5], "z": 1});
        assert!(contains(&v, &data));
        let bad = serde_json::json!({"PublicBukkitValues": {"items:rarity": "rare"}});
        assert!(!custom_data_matches(&Value::String(r#"{PublicBukkitValues: {"items:rarity": "common"}}"#.into()), &bad));
    }

    #[test]
    fn composite_with_conditions() {
        let def = serde_json::json!({
            "type": "minecraft:select", "property": "minecraft:display_context",
            "cases": [{"when": "gui", "model": {"type": "minecraft:composite", "models": [
                {"type": "minecraft:condition", "property": "minecraft:component", "predicate": "minecraft:custom_data",
                 "value": "{PublicBukkitValues: {\"items:rarity\": \"rare\"}}",
                 "on_true": {"type": "minecraft:condition", "property": "minecraft:selected",
                    "on_true": {"type": "minecraft:model", "model": "z1:sel"},
                    "on_false": {"type": "minecraft:model", "model": "z1:rare"}},
                 "on_false": {"type": "minecraft:model", "model": "z1:bg"}},
                {"type": "minecraft:model", "model": "z1:item", "tints": [{"type": "minecraft:custom_model_data", "index": 0, "default": 16777215}]}
            ]}}],
            "fallback": {"type": "minecraft:model", "model": "z1:item"}
        });
        let mut ctx = Ctx { custom_data: serde_json::json!({"PublicBukkitValues": {"items:rarity": "rare"}}), ..Default::default() };
        ctx.colors = vec![0x112233];
        let mut out = Vec::new();
        resolve(&def, &ctx, &mut out);
        assert_eq!(out, vec![("z1:rare".to_string(), vec![]), ("z1:item".to_string(), vec![Some(0x112233)])]);
        let range = serde_json::json!({"type": "range_dispatch", "property": "custom_model_data", "entries": [
            {"threshold": 1, "model": {"type": "model", "model": "a"}}, {"threshold": 5, "model": {"type": "model", "model": "b"}}],
            "fallback": {"type": "model", "model": "f"}});
        let mut out = Vec::new();
        resolve(&range, &Ctx { floats: vec![5.0], ..Default::default() }, &mut out);
        assert_eq!(out[0].0, "b");
        let mut out = Vec::new();
        resolve(&range, &Ctx::default(), &mut out);
        assert_eq!(out[0].0, "f");
    }
}
