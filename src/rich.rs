//! Texte riche des composants (Adventure / FormattedText) : couleurs, gras, traductions,
//! codes § hérités ; noms et lore des objets.

use azalea::FormattedText;
use azalea::chat::translatable_component::PrimitiveOrComponent;
use azalea_inventory::components::{CustomName, ItemName, Lore, Rarity, TooltipDisplay};
use azalea_inventory::ItemStack;
use std::sync::Arc;

/// Un morceau de texte d'un seul style. `color` en 0xRRGGBB.
#[derive(Clone, Debug, PartialEq)]
pub struct Span {
    pub text: String,
    pub color: u32,
    pub bold: bool,
    /// Police du composant (None = minecraft:default).
    pub font: Option<Arc<str>>,
    /// Couleur d'ombre ARGB imposée (`shadow_color` ; alpha 0 = pas d'ombre).
    pub shadow: Option<u32>,
}

impl Span {
    pub fn new(text: impl Into<String>, color: u32) -> Span {
        Span { text: text.into(), color, bold: false, font: None, shadow: None }
    }
}

pub type Line = Vec<Span>;

#[derive(Clone, Default)]
struct St {
    color: u32,
    bold: bool,
    font: Option<Arc<str>>,
    shadow: Option<u32>,
}

impl St {
    fn color(color: u32) -> St {
        St { color, ..Default::default() }
    }
}

/// Couleurs des codes § 0-f.
const LEGACY: [u32; 16] = [
    0x000000, 0x0000AA, 0x00AA00, 0x00AAAA, 0xAA0000, 0xAA00AA, 0xFFAA00, 0xAAAAAA, 0x555555, 0x5555FF, 0x55FF55, 0x55FFFF, 0xFF5555,
    0xFF55FF, 0xFFFF55, 0xFFFFFF,
];

fn push(out: &mut Line, text: &str, st: &St) {
    if text.is_empty() {
        return;
    }
    // Codes § hérités dans le texte brut (encore courants sur les serveurs).
    let mut cur = st.clone();
    let mut buf = String::new();
    let mut it = text.chars().peekable();
    while let Some(c) = it.next() {
        if c == '§' {
            if let Some(code) = it.next() {
                flush(out, &mut buf, &cur);
                match code.to_ascii_lowercase() {
                    d @ ('0'..='9' | 'a'..='f') => cur = St { color: LEGACY[d.to_digit(16).unwrap_or(15) as usize], bold: false, ..st.clone() },
                    'l' => cur.bold = true,
                    'r' => cur = st.clone(),
                    _ => {}
                }
            }
            continue;
        }
        buf.push(c);
    }
    flush(out, &mut buf, &cur);
}

fn flush(out: &mut Line, buf: &mut String, st: &St) {
    if buf.is_empty() {
        return;
    }
    match out.last_mut() {
        Some(l) if l.color == st.color && l.bold == st.bold && l.font == st.font && l.shadow == st.shadow => l.text.push_str(buf),
        _ => out.push(Span { text: buf.clone(), color: st.color, bold: st.bold, font: st.font.clone(), shadow: st.shadow }),
    }
    buf.clear();
}

/// Remplace %s / %1$s par les arguments.
fn format(pattern: &str, args: &[String]) -> String {
    let mut out = String::new();
    let mut next = 0;
    let mut it = pattern.chars().peekable();
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        match it.peek().copied() {
            Some('%') => {
                it.next();
                out.push('%');
            }
            Some('s') => {
                it.next();
                out.push_str(args.get(next).map(|s| s.as_str()).unwrap_or(""));
                next += 1;
            }
            Some(d) if d.is_ascii_digit() => {
                let mut n = String::new();
                while let Some(&d) = it.peek().filter(|d| d.is_ascii_digit()) {
                    n.push(d);
                    it.next();
                }
                if it.next() == Some('$') && it.next() == Some('s') {
                    let i = n.parse::<usize>().unwrap_or(1).saturating_sub(1);
                    out.push_str(args.get(i).map(|s| s.as_str()).unwrap_or(""));
                } else {
                    out.push('%');
                    out.push_str(&n);
                }
            }
            _ => out.push('%'),
        }
    }
    out
}

fn walk(t: &FormattedText, parent: &St, out: &mut Line) {
    let style = &t.get_base().style;
    let st = St {
        color: style.color.as_ref().map(|c| c.value & 0xFFFFFF).unwrap_or(parent.color),
        bold: style.bold.unwrap_or(parent.bold),
        font: match &style.font {
            // minecraft:default et la police par défaut sont la même chose.
            Some(f) if f == "minecraft:default" || f == "default" => None,
            Some(f) => Some(Arc::from(f.as_str())),
            None => parent.font.clone(),
        },
        shadow: style.shadow_color.or(parent.shadow),
    };
    match t {
        FormattedText::Text(c) => push(out, &c.text, &st),
        FormattedText::Translatable(c) => {
            // Les arguments sont aplatis dans le style du texte traduit.
            let args: Vec<String> = c
                .args
                .iter()
                .map(|a| match a {
                    PrimitiveOrComponent::FormattedText(f) => plain(&line(f, st.color)),
                    PrimitiveOrComponent::String(s) => s.clone(),
                    PrimitiveOrComponent::Boolean(b) => b.to_string(),
                    PrimitiveOrComponent::Short(v) => v.to_string(),
                    PrimitiveOrComponent::Integer(v) => v.to_string(),
                    PrimitiveOrComponent::Long(v) => v.to_string(),
                    PrimitiveOrComponent::Float(v) => v.to_string(),
                    PrimitiveOrComponent::Double(v) => v.to_string(),
                })
                .collect();
            let pattern = crate::lang::get(&c.key).or(c.fallback.as_deref()).unwrap_or(&c.key);
            push(out, &format(pattern, &args), &st);
        }
    }
    for s in &t.get_base().siblings {
        walk(s, &st, out);
    }
}

/// Composant → morceaux stylés, avec la couleur par défaut donnée.
pub fn line(t: &FormattedText, color: u32) -> Line {
    let mut out = Vec::new();
    walk(t, &St::color(color), &mut out);
    out
}

/// Texte simple d'une seule couleur.
pub fn text(t: impl Into<String>, color: u32) -> Line {
    vec![Span::new(t, color)]
}

pub fn plain(l: &Line) -> String {
    l.iter().map(|s| s.text.as_str()).collect()
}

fn rarity_color(stack: &ItemStack) -> u32 {
    match stack.get_component::<Rarity>().map(|r| *r) {
        Some(Rarity::Uncommon) => 0xFFFF55,
        Some(Rarity::Rare) => 0x55FFFF,
        Some(Rarity::Epic) => 0xFF55FF,
        _ => 0xFFFFFF,
    }
}

/// Nom affiché : custom_name, sinon item_name du serveur, sinon la traduction de l'objet.
pub fn name(stack: &ItemStack) -> Line {
    let col = rarity_color(stack);
    let patch = stack.component_patch();
    if let Some(n) = patch.get::<CustomName>() {
        return line(&n.name, col);
    }
    if let Some(n) = patch.get::<ItemName>() {
        return line(&n.name, col);
    }
    vec![Span::new(crate::lang::item_name(stack.kind().to_str()), col)]
}

/// Infobulle complète (nom + lore) ; vide si le serveur la cache.
pub fn tooltip(stack: &ItemStack) -> Vec<Line> {
    if stack.is_empty() || stack.get_component::<TooltipDisplay>().is_some_and(|t| t.hide_tooltip) {
        return Vec::new();
    }
    let mut out = vec![name(stack)];
    if let Some(l) = stack.get_component::<Lore>() {
        for t in &l.lines {
            out.push(line(t, 0xAA00AA));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_and_format() {
        let mut l = Vec::new();
        push(&mut l, "§aVert §lgras§r normal", &St::color(0xFFFFFF));
        assert_eq!(l.len(), 3);
        assert_eq!(l[0].color, 0x55FF55);
        assert!(l[1].bold);
        assert_eq!(l[2].color, 0xFFFFFF);
        assert_eq!(format("%s a %2$s et %1$s, 100%%", &["A".into(), "B".into()]), "A a B et A, 100%");
    }

    #[test]
    fn json_component() {
        let t: FormattedText = serde_json::from_value(serde_json::json!({
            "text": "", "extra": [{"text": "Épée ", "color": "gold"}, {"text": "du roi", "color": "#123456", "bold": true}]
        }))
        .unwrap();
        let l = line(&t, 0xFFFFFF);
        assert_eq!(plain(&l), "Épée du roi");
        assert_eq!(l[0].color, 0xFFAA00);
        assert_eq!(l[1].color, 0x123456);
        assert!(l[1].bold);
    }
}
