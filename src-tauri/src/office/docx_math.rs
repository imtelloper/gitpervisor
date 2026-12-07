//! Word 수식(OMML `m:oMath`) → 화면용 `MathNode`. 설계 DOCS/office-viewer-design.md 「⑤ 보기 보완 › Word」.
//! 화면이 MathML 로 옮긴다. 모르는 요소는 안의 글자를 이은 `text` 로 내려간다 — 수식을 통째로 잃지 않는다.

use serde::Serialize;

use super::ooxml_package::OoxmlNode;

fn is_false(b: &bool) -> bool {
    !*b
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(tag = "m", rename_all = "camelCase")]
pub enum MathNode {
    Row { items: Vec<MathNode> },
    Text {
        text: String,
        /// `m:nor` — 기울이지 않는 보통 글자.
        #[serde(skip_serializing_if = "is_false")]
        plain: bool,
    },
    Frac { num: Box<MathNode>, den: Box<MathNode> },
    Sup { base: Box<MathNode>, sup: Box<MathNode> },
    Sub { base: Box<MathNode>, sub: Box<MathNode> },
    Subsup { base: Box<MathNode>, sub: Box<MathNode>, sup: Box<MathNode> },
    Rad {
        #[serde(skip_serializing_if = "Option::is_none")]
        deg: Option<Box<MathNode>>,
        body: Box<MathNode>,
    },
    Nary {
        op: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        sub: Option<Box<MathNode>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        sup: Option<Box<MathNode>>,
        body: Box<MathNode>,
    },
    Delim { open: String, close: String, sep: String, items: Vec<MathNode> },
    Func { name: Box<MathNode>, arg: Box<MathNode> },
    Matrix { rows: Vec<Vec<MathNode>> },
    Over { body: Box<MathNode>, mark: String },
    Under { body: Box<MathNode>, mark: String },
}

/// `m:oMath`(또는 `m:e` 같은 인자 하나) → 자식들을 이은 줄. 자식이 하나면 그것 그대로.
pub(super) fn omml_math(node: &OoxmlNode) -> MathNode {
    let mut items: Vec<MathNode> = node.children.iter().filter_map(math_element).collect();
    if items.len() == 1 {
        items.remove(0)
    } else {
        MathNode::Row { items }
    }
}

fn arg(parent: &OoxmlNode, name: &str) -> Box<MathNode> {
    Box::new(parent.child(name).map(omml_math).unwrap_or(MathNode::Row { items: Vec::new() }))
}

/// 비어 있으면(자리만 있는 인자) None.
fn optional_arg(parent: &OoxmlNode, name: &str) -> Option<Box<MathNode>> {
    parent.child(name).filter(|n| n.children.iter().any(|c| math_element(c).is_some())).map(|n| Box::new(omml_math(n)))
}

/// `xxxPr/<name> m:val` — 값이 비어 있으면 "" (begChr="" = 괄호 없음).
fn pr_val<'a>(el: &'a OoxmlNode, pr: &str, name: &str) -> Option<&'a str> {
    el.child(pr)?.child(name).map(|n| n.attr("val").unwrap_or(""))
}

/// on/off 속성 — 요소만 있고 val 이 없으면 켜짐.
fn pr_flag(el: &OoxmlNode, pr: &str, name: &str) -> bool {
    pr_val(el, pr, name).is_some_and(|v| !matches!(v, "0" | "false" | "off"))
}

fn plain_text(node: &OoxmlNode) -> String {
    let mut out = String::new();
    collect_text(node, &mut out);
    out
}

fn collect_text(node: &OoxmlNode, out: &mut String) {
    if node.name == "t" {
        out.push_str(&node.text);
    }
    for c in &node.children {
        collect_text(c, out);
    }
}

fn math_element(c: &OoxmlNode) -> Option<MathNode> {
    let over_under = |top: bool, body: Box<MathNode>, mark: String| if top { MathNode::Over { body, mark } } else { MathNode::Under { body, mark } };
    Some(match c.name.as_str() {
        "r" => MathNode::Text { text: plain_text(c), plain: pr_flag(c, "rPr", "nor") },
        "f" => MathNode::Frac { num: arg(c, "num"), den: arg(c, "den") },
        "sSup" => MathNode::Sup { base: arg(c, "e"), sup: arg(c, "sup") },
        "sSub" => MathNode::Sub { base: arg(c, "e"), sub: arg(c, "sub") },
        "sSubSup" => MathNode::Subsup { base: arg(c, "e"), sub: arg(c, "sub"), sup: arg(c, "sup") },
        "rad" => MathNode::Rad { deg: if pr_flag(c, "radPr", "degHide") { None } else { optional_arg(c, "deg") }, body: arg(c, "e") },
        "nary" => MathNode::Nary {
            op: pr_val(c, "naryPr", "chr").filter(|v| !v.is_empty()).unwrap_or("\u{222B}").to_string(),
            sub: if pr_flag(c, "naryPr", "subHide") { None } else { optional_arg(c, "sub") },
            sup: if pr_flag(c, "naryPr", "supHide") { None } else { optional_arg(c, "sup") },
            body: arg(c, "e"),
        },
        "d" => MathNode::Delim {
            open: pr_val(c, "dPr", "begChr").unwrap_or("(").to_string(),
            close: pr_val(c, "dPr", "endChr").unwrap_or(")").to_string(),
            sep: pr_val(c, "dPr", "sepChr").unwrap_or("|").to_string(),
            items: c.children_named("e").map(omml_math).collect(),
        },
        "func" => MathNode::Func { name: arg(c, "fName"), arg: arg(c, "e") },
        "m" => MathNode::Matrix { rows: c.children_named("mr").map(|mr| mr.children_named("e").map(omml_math).collect()).collect() },
        "acc" => MathNode::Over { body: arg(c, "e"), mark: pr_val(c, "accPr", "chr").unwrap_or("\u{0302}").to_string() },
        // 막대 · 묶음 기호의 기본 자리는 아래(bot)다.
        "bar" => {
            let top = pr_val(c, "barPr", "pos") == Some("top");
            over_under(top, arg(c, "e"), if top { "\u{00AF}" } else { "_" }.to_string())
        }
        "groupChr" => over_under(
            pr_val(c, "groupChrPr", "pos") == Some("top"),
            arg(c, "e"),
            pr_val(c, "groupChrPr", "chr").unwrap_or("\u{23DF}").to_string(),
        ),
        "limLow" => MathNode::Under { body: arg(c, "e"), mark: c.child("lim").map(plain_text).unwrap_or_default() },
        "limUpp" => MathNode::Over { body: arg(c, "e"), mark: c.child("lim").map(plain_text).unwrap_or_default() },
        name if name.ends_with("Pr") => return None,
        _ => {
            let text = plain_text(c);
            if text.is_empty() {
                return None;
            }
            MathNode::Text { text, plain: false }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::office::ooxml_package::parse_ooxml_tree;
    use serde_json::json;

    fn math(inner: &str) -> serde_json::Value {
        let tree = parse_ooxml_tree(format!("<m:oMath>{inner}</m:oMath>").as_bytes()).unwrap();
        serde_json::to_value(omml_math(&tree)).unwrap()
    }

    fn r(t: &str) -> String {
        format!("<m:r><m:t>{t}</m:t></m:r>")
    }

    fn t(s: &str) -> serde_json::Value {
        json!({ "m": "text", "text": s })
    }

    #[test]
    fn docx_math_structures() {
        assert_eq!(math(&format!("<m:f><m:fPr/><m:num>{}</m:num><m:den>{}</m:den></m:f>", r("a"), r("b"))), json!({ "m": "frac", "num": t("a"), "den": t("b") }));
        assert_eq!(math(&format!("<m:sSup><m:e>{}</m:e><m:sup>{}</m:sup></m:sSup>", r("x"), r("2"))), json!({ "m": "sup", "base": t("x"), "sup": t("2") }));
        assert_eq!(math(&format!("<m:sSub><m:e>{}</m:e><m:sub>{}</m:sub></m:sSub>", r("x"), r("i"))), json!({ "m": "sub", "base": t("x"), "sub": t("i") }));
        assert_eq!(
            math(&format!("<m:sSubSup><m:e>{}</m:e><m:sub>{}</m:sub><m:sup>{}</m:sup></m:sSubSup>", r("x"), r("i"), r("2"))),
            json!({ "m": "subsup", "base": t("x"), "sub": t("i"), "sup": t("2") })
        );
        // degHide → 제곱근(차수 없음), 차수가 있으면 deg
        assert_eq!(math(&format!(r#"<m:rad><m:radPr><m:degHide m:val="1"/></m:radPr><m:deg/><m:e>{}</m:e></m:rad>"#, r("x"))), json!({ "m": "rad", "body": t("x") }));
        assert_eq!(math(&format!("<m:rad><m:deg>{}</m:deg><m:e>{}</m:e></m:rad>", r("3"), r("x"))), json!({ "m": "rad", "deg": t("3"), "body": t("x") }));
        // chr 없음 → ∫, subHide → 아래 첨자 없음
        assert_eq!(
            math(&format!(r#"<m:nary><m:naryPr><m:subHide m:val="1"/></m:naryPr><m:sub/><m:sup>{}</m:sup><m:e>{}</m:e></m:nary>"#, r("b"), r("f"))),
            json!({ "m": "nary", "op": "\u{222B}", "sup": t("b"), "body": t("f") })
        );
        assert_eq!(
            math(&format!(r#"<m:nary><m:naryPr><m:chr m:val="∑"/></m:naryPr><m:sub>{}</m:sub><m:sup>{}</m:sup><m:e>{}</m:e></m:nary>"#, r("i"), r("n"), r("i"))),
            json!({ "m": "nary", "op": "∑", "sub": t("i"), "sup": t("n"), "body": t("i") })
        );
        // d: 기본 ( ) |, begChr="" 는 괄호 없음
        assert_eq!(math(&format!("<m:d><m:e>{}</m:e><m:e>{}</m:e></m:d>", r("a"), r("b"))), json!({ "m": "delim", "open": "(", "close": ")", "sep": "|", "items": [t("a"), t("b")] }));
        assert_eq!(
            math(&format!(r#"<m:d><m:dPr><m:begChr m:val="["/><m:endChr m:val=""/></m:dPr><m:e>{}</m:e></m:d>"#, r("a"))),
            json!({ "m": "delim", "open": "[", "close": "", "sep": "|", "items": [t("a")] })
        );
        assert_eq!(
            math(&format!(r#"<m:func><m:fName><m:r><m:rPr><m:sty m:val="p"/></m:rPr><m:t>sin</m:t></m:r></m:fName><m:e>{}</m:e></m:func>"#, r("x"))),
            json!({ "m": "func", "name": t("sin"), "arg": t("x") })
        );
        assert_eq!(
            math(&format!("<m:m><m:mPr/><m:mr><m:e>{}</m:e><m:e>{}</m:e></m:mr><m:mr><m:e>{}</m:e><m:e>{}</m:e></m:mr></m:m>", r("1"), r("0"), r("0"), r("1"))),
            json!({ "m": "matrix", "rows": [[t("1"), t("0")], [t("0"), t("1")]] })
        );
        assert_eq!(math(&format!(r#"<m:acc><m:accPr><m:chr m:val="̃"/></m:accPr><m:e>{}</m:e></m:acc>"#, r("a"))), json!({ "m": "over", "body": t("a"), "mark": "\u{0303}" }));
        assert_eq!(math(&format!("<m:acc><m:e>{}</m:e></m:acc>", r("a"))), json!({ "m": "over", "body": t("a"), "mark": "\u{0302}" }));
        assert_eq!(math(&format!(r#"<m:bar><m:barPr><m:pos m:val="top"/></m:barPr><m:e>{}</m:e></m:bar>"#, r("x"))), json!({ "m": "over", "body": t("x"), "mark": "\u{00AF}" }));
        assert_eq!(math(&format!("<m:bar><m:e>{}</m:e></m:bar>", r("x"))), json!({ "m": "under", "body": t("x"), "mark": "_" }));
        assert_eq!(math(&format!("<m:groupChr><m:e>{}</m:e></m:groupChr>", r("x"))), json!({ "m": "under", "body": t("x"), "mark": "\u{23DF}" }));
        assert_eq!(
            math(&format!("<m:limLow><m:e>{}</m:e><m:lim>{}{}</m:lim></m:limLow>", r("lim"), r("n→"), r("∞"))),
            json!({ "m": "under", "body": t("lim"), "mark": "n→∞" })
        );
        // m:nor → 기울이지 않음 · 여러 자식 → row · 모르는 요소 → 글자
        assert_eq!(
            math(&format!(r#"<m:r><m:rPr><m:nor/></m:rPr><m:t>if</m:t></m:r>{}<m:eqArr><m:e>{}</m:e><m:e>{}</m:e></m:eqArr>"#, r("x"), r("a=1"), r("b=2"))),
            json!({ "m": "row", "items": [{ "m": "text", "text": "if", "plain": true }, t("x"), t("a=1b=2")] })
        );
    }
}
