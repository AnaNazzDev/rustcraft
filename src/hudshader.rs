//! Shader de texte des HUD de serveur (BetterHud) rejoué côté processeur.
//! Le pack remplace `minecraft:shaders/core/text.vsh` : les glyphes de ses polices ont
//! un ascent énorme qui les envoie sous l'écran ; le shader lit dans la coordonnée y
//! un numéro d'élément (bits hauts), ramène le glyphe à sa place puis applique les
//! instructions du cas (`switch (id)`) : opacité, ancrage en % de l'écran, étirement.
//! On ne gère que les formes d'instruction générées par BetterHud ; un shader
//! inconnu est ignoré.

use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Op {
    Opacity(f64),
    XGui(f64),
    YGui(f64),
    Layer(f64),
    /// pos = (pos − a) × k + b
    PosX(f64, f64, f64),
    PosY(f64, f64, f64),
}

#[derive(Debug, Default)]
pub struct HudShader {
    height_bit: u32,
    max_bit: u32,
    offset: f64,
    cases: HashMap<i64, Vec<Op>>,
}

/// Résultat pour un sommet : position GUI et opacité.
pub struct Vertex {
    pub x: f64,
    pub y: f64,
    pub opacity: f64,
}

fn define(src: &str, name: &str, default: i64) -> i64 {
    src.lines()
        .filter_map(|l| l.trim().strip_prefix("#define "))
        .filter_map(|l| l.split_once(char::is_whitespace))
        .find(|(n, _)| *n == name)
        .and_then(|(_, v)| v.trim().parse().ok())
        .unwrap_or(default)
}

fn num(s: &str) -> Option<f64> {
    s.trim().trim_start_matches('(').trim_end_matches(')').trim().parse().ok()
}

/// `ui.x * N / D` → N / D
fn percent(s: &str, axis: &str) -> Option<f64> {
    let rest = s.trim().strip_prefix(axis)?.trim().strip_prefix('*')?;
    let (n, d) = rest.split_once('/')?;
    Some(num(n)? / num(d)?)
}

/// `(pos.y - (A)) * K + (B)`
fn affine(s: &str, axis: &str) -> Option<(f64, f64, f64)> {
    let s = s.trim().strip_prefix('(')?.trim().strip_prefix(axis)?.trim().strip_prefix('-')?.trim();
    let (a, rest) = s.split_once(")) *").or_else(|| s.split_once("))*"))?;
    let (k, b) = rest.split_once('+')?;
    Some((num(a)?, num(k)?, num(b)?))
}

fn op(st: &str) -> Option<Op> {
    let (lhs, rhs) = st.split_once('=')?;
    match lhs.trim() {
        "opacity" => num(rhs).map(Op::Opacity),
        "layer" => num(rhs).map(Op::Layer),
        "xGui" => percent(rhs, "ui.x").map(Op::XGui),
        "yGui" => percent(rhs, "ui.y").map(Op::YGui),
        "pos.x" => affine(rhs, "pos.x").map(|(a, k, b)| Op::PosX(a, k, b)),
        "pos.y" => affine(rhs, "pos.y").map(|(a, k, b)| Op::PosY(a, k, b)),
        _ => None,
    }
}

impl HudShader {
    /// Analyse le `text.vsh` d'un pack ; None si ce n'est pas un shader de ce type.
    pub fn parse(src: &str) -> Option<HudShader> {
        if !src.contains("HEIGHT_BIT") || !src.contains("ADD_OFFSET") {
            return None;
        }
        let start = src.find("switch (id)")?;
        let open = start + src[start..].find('{')?;
        let mut depth = 0;
        let mut end = None;
        for (i, ch) in src[open..].char_indices() {
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(open + i);
                        break;
                    }
                }
                _ => {}
            }
        }
        let body = &src[open + 1..end?];
        let mut cases: HashMap<i64, Vec<Op>> = HashMap::new();
        let mut cur: Option<i64> = None;
        let mut unknown = 0;
        for st in body.split(';') {
            let mut st = st.trim();
            while let Some(rest) = st.strip_prefix("case ") {
                let (n, after) = rest.split_once(':')?;
                cur = Some(n.trim().parse().ok()?);
                cases.entry(cur?).or_default();
                st = after.trim();
            }
            if st.is_empty() || st == "break" {
                continue;
            }
            match (cur, op(st)) {
                (Some(id), Some(o)) => cases.entry(id).or_default().push(o),
                _ => unknown += 1,
            }
        }
        if unknown > 0 {
            log::warn!("text.vsh : {unknown} instructions non comprises");
        }
        let sh = HudShader {
            height_bit: define(src, "HEIGHT_BIT", 13) as u32,
            max_bit: define(src, "MAX_BIT", 10) as u32,
            offset: (define(src, "ADD_OFFSET", 4095) + define(src, "DEFAULT_OFFSET", 10)) as f64,
            cases,
        };
        log::info!("text.vsh du pack : {} cas de HUD", sh.cases.len());
        Some(sh)
    }

    /// Applique le shader à un sommet en coordonnées GUI ; `ui` = taille de l'écran GUI.
    pub fn apply(&self, x: f64, y: f64, ui: (f64, f64)) -> Vertex {
        let mut v = Vertex { x, y, opacity: 1.0 };
        if y < ui.1 {
            return v;
        }
        let bit = (y as i64) >> self.height_bit;
        if (bit >> self.max_bit) & 1 != 1 {
            return v;
        }
        let id = bit - (1 << self.max_bit);
        v.x -= 0.5 * ui.0;
        v.y -= (bit << self.height_bit) as f64 + self.offset;
        let (mut xg, mut yg) = (0.0, 0.0);
        for o in self.cases.get(&id).map(|c| c.as_slice()).unwrap_or(&[]) {
            match *o {
                Op::Opacity(a) => v.opacity = a,
                Op::XGui(p) => xg = ui.0 * p,
                Op::YGui(p) => yg = ui.1 * p,
                Op::Layer(_) => {}
                Op::PosX(a, k, b) => v.x = (v.x - a) * k + b,
                Op::PosY(a, k, b) => v.y = (v.y - a) * k + b,
            }
        }
        v.x += xg;
        v.y += yg;
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: &str = "#define HEIGHT_BIT 13\n#define MAX_BIT 10\n#define ADD_OFFSET 4095\n#define DEFAULT_OFFSET 10\n\
        void main() {if (x) {switch (id) {case 1:break;case 3:layer = 1;break;case 4:opacity = 0.5;pos.y = (pos.y - (2)) * 1500.0 + (3);break;\
        case 7:xGui = ui.x * 10.0 / 100.0;yGui = ui.y * 50.0 / 100.0;break;}pos.x += xGui;}}";

    #[test]
    fn parse_and_apply() {
        let s = HudShader::parse(SRC).unwrap();
        assert_eq!(s.cases[&4], vec![Op::Opacity(0.5), Op::PosY(2.0, 1500.0, 3.0)]);
        assert_eq!(s.cases[&3], vec![Op::Layer(1.0)]);
        // élément 7, 20 px sous le haut du bloc
        let y = (((1024 + 7) << 13) + 4105 + 20) as f64;
        let v = s.apply(200.0 + 5.0, y, (400.0, 240.0));
        assert_eq!((v.x, v.y), (5.0 + 40.0, 20.0 + 120.0));
        // sur l'écran : inchangé
        let v = s.apply(10.0, 10.0, (400.0, 240.0));
        assert_eq!((v.x, v.y), (10.0, 10.0));
    }
}
