#[cfg(test)]
use std::cell::Cell;

#[cfg(test)]
thread_local! {
    static PARSE_CALLS: Cell<usize> = const { Cell::new(0) };
}

#[derive(Clone, Debug, Default)]
pub struct Stylesheet {
    pub rules: Vec<Rule>,
    /// css-counter-styles-3: the @counter-style rules (source order).
    pub counter_styles: Vec<CounterStyleRule>,
    /// css-namespaces: the @namespace declarations (prefix, uri); the
    /// default namespace has an empty prefix.
    pub namespaces: Vec<(String, String)>,
    /// css-cascade-5: the declared layer names, in declaration order.
    pub layers: Vec<String>,
    /// `@keyframes` blocks: name → (stop percent, declarations) in source order.
    pub keyframes: Vec<KeyframesRule>,
}

/// One `@counter-style` block (css-counter-styles-3 section 6).
#[derive(Clone, Debug, Default)]
pub struct CounterStyleRule {
    pub name: String,
    /// numeric | symbolic | alphabetic | decimal | none (the subset this
    /// engine renders; the other systems degrade to decimal).
    pub system: String,
    /// The symbols (strings, in declaration order).
    pub symbols: Vec<String>,
    pub prefix: String,
    pub suffix: String,
}

/// One `@keyframes` block. Stops keep their declaration order; the stop
/// percent is 0 for `from`, 100 for `to`, else the literal percentage.
#[derive(Clone, Debug)]
pub struct KeyframesRule {
    pub name: String,
    pub stops: Vec<(f32, Vec<Declaration>)>,
}

impl Stylesheet {
    pub fn parse(source: &str) -> Stylesheet {
        #[cfg(test)]
        PARSE_CALLS.with(|count| count.set(count.get().saturating_add(1)));
        Parser::new(source).parse_stylesheet()
    }
}

#[cfg(test)]
pub(crate) fn reset_stylesheet_parse_call_count() {
    PARSE_CALLS.with(|count| count.set(0));
}

#[cfg(test)]
pub(crate) fn stylesheet_parse_call_count() -> usize {
    PARSE_CALLS.with(|count| count.get())
}

#[derive(Clone, Debug)]
pub struct Rule {
    pub selectors: Vec<Selector>,
    pub declarations: Vec<Declaration>,
    pub order: u32,
    pub media: Option<String>,
    /// css-cascade-5: the rule's layer index into the stylesheet's layer
    /// list (None = unlayered, which wins over any layer).
    pub layer: Option<usize>,
}

#[derive(Clone, Debug)]
pub struct Declaration {
    pub name: String,
    pub value: String,
    /// css-cascade-5: !important (the declaration beats the normal ones in
    /// the cascade).
    pub important: bool,
}

#[derive(Clone, Debug)]
pub struct Selector {
    pub parts: Vec<CompoundSelector>,
    /// css-selectors-3 section 8: the combinator BETWEEN parts[i] and
    /// parts[i+1] (combinators.len() == parts.len().saturating_sub(1);
    /// an empty vec means all-descendant — the legacy form).
    pub combinators: Vec<Combinator>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Combinator {
    /// `A B` — B's ancestor is A.
    Descendant,
    /// `A > B` — B's parent is A.
    Child,
    /// `A + B` — B's previous element sibling is A.
    NextSibling,
    /// `A ~ B` — some earlier element sibling of B is A.
    SubsequentSibling,
}

impl Selector {
    pub fn specificity(&self) -> Specificity {
        self.parts
            .iter()
            .fold(Specificity::default(), |acc, part| acc.add(part.specificity()))
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Specificity {
    pub ids: u16,
    pub classes: u16,
    pub tags: u16,
}

impl Specificity {
    /// css-selectors-4 section 3.1: :is()/:not() take the specificity of
    /// their MOST specific argument; :where() is always zero.
    pub fn max_of(parts: &[CompoundSelector]) -> Specificity {
        parts
            .iter()
            .map(CompoundSelector::specificity)
            .fold(
                Specificity::default(),
                |a, b| Specificity {
                    ids: a.ids.max(b.ids),
                    classes: a.classes.max(b.classes),
                    tags: a.tags.max(b.tags),
                },
            )
    }

    pub fn add(self, other: Specificity) -> Specificity {
        Specificity {
            ids: self.ids.saturating_add(other.ids),
            classes: self.classes.saturating_add(other.classes),
            tags: self.tags.saturating_add(other.tags),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PseudoElement {
    Before,
    After,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]

pub struct CompoundSelector {
    pub tag: Option<String>,
    pub id: Option<String>,
    pub classes: Vec<String>,
    pub attributes: Vec<AttributeSelector>,
    pub pseudo_classes: Vec<PseudoClass>,
    /// `::before` / `::after` (and the single-colon legacy forms).
    pub pseudo_element: Option<PseudoElement>,
    pub unsupported: bool,
}

impl CompoundSelector {
    pub fn specificity(&self) -> Specificity {
        let mut specificity = Specificity::default();
        if self.id.is_some() {
            specificity.ids = 1;
        }
        for pseudo in &self.pseudo_classes {
            match pseudo {
                // css-selectors-4 section 3.1: :is()/:not() take the
                // specificity of their most specific argument; :where() is
                // always zero.
                PseudoClass::Is(parts)
                | PseudoClass::Not(parts)
                | PseudoClass::HasDescendant(parts)
                | PseudoClass::HasChild(parts) => {
                    specificity = specificity.add(Specificity::max_of(parts));
                }
                PseudoClass::Where(_) => {}
                _ => {
                    specificity.classes = specificity.classes.saturating_add(1);
                }
            }
        }
        // css-selectors-3 section 9: each class selector adds one class
        // level (a bare `.mark` must out-rank a tag selector).
        for _class in &self.classes {
            specificity.classes = specificity.classes.saturating_add(1);
        }
        // css-selectors-3 section 9: attribute selectors also count at the
        // class level ([att] outranks a bare tag selector).
        for _attr in &self.attributes {
            specificity.classes = specificity.classes.saturating_add(1);
        }
        // css-selectors-3 section 9: pseudo-elements count at the TYPE
        // level (`q::before` is a=0 b=0 c=2).
        if self.pseudo_element.is_some() {
            specificity.tags = specificity.tags.saturating_add(1);
        }
        if self.tag.is_some() {
            specificity.tags = 1;
        }
        specificity
    }
}

/// css-selectors-3 section 6.3: the attribute match operator.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AttrMatch {
    /// [attr="value"] — exact.
    Exact,
    /// [attr~="value"] — a whitespace-separated word.
    Word,
    /// [attr|="value"] — the value or a hyphen-prefix (lang|= en).
    Hyphen,
    /// [attr^="value"] — a prefix.
    Prefix,
    /// [attr$="value"] — a suffix.
    Suffix,
    /// [attr*="value"] — a substring.
    Substring,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AttributeSelector {
    pub name: String,
    pub value: Option<String>,
    pub match_op: AttrMatch,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PseudoClass {
    Link,
    /// css-selectors-4 section 8.1: :any-link matches a, area and link
    /// elements with an href (source or visited-agnostic).
    AnyLink,
    Visited,
    Hover,
    Root,
    NthChild(NthChildPattern),
    /// css-selectors-3 6.6.4: :nth-last-child(an+b) — the index counts
    /// from the end.
    NthLastChild(NthChildPattern),
    /// css-selectors-3 6.6.6: :only-child — the parent's only element.
    OnlyChild,
    /// css-selectors-3 6.6.5: the of-type index pseudo-classes (the index
    /// counts only the same-tag siblings).
    NthOfType(NthChildPattern),
    NthLastOfType(NthChildPattern),
    OnlyOfType,
    // HTML 4.16.3 pseudo-classes decided from content attributes alone.
    Disabled,
    Enabled,
    Checked,
    Default,
    Required,
    Optional,
    ReadOnly,
    ReadWrite,
    Valid,
    Invalid,
    // HTML 4.16.3 pseudo-classes with a functional form.
    Heading(Option<u8>),
    Dir(DirValue),
    Open,
    Indeterminate,
    PlaceholderShown,
    Modal,
    // css-selectors-4 sections 3.1/4.3: the logical combinations take
    // compound selector lists (the combinators inside the arguments stay
    // unsupported; the argument specificity folds per the rules).
    Is(Vec<CompoundSelector>),
    Where(Vec<CompoundSelector>),
    Not(Vec<CompoundSelector>),
    /// css-selectors-4 section 5.3: no element or text children.
    Empty,
    /// css-selectors-4 section 4.6: an element matching the inner selector
    /// exists among the descendants (HasDescendant) or the direct children
    /// (HasChild).
    HasDescendant(Vec<CompoundSelector>),
    HasChild(Vec<CompoundSelector>),
    /// css-selectors-4 section 8: the state-dependent pseudo-classes.
    Target,
    Focus,
    /// css-selectors-4 section 9: :scope — the scoping root (the html).
    Scope,
    /// css-selectors-4 section 3.5: :lang(<codes>) — the element's language
    /// matches the codes (the ancestor's lang attribute counts).
    Lang(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirValue {
    Ltr,
    Rtl,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NthChildPattern {
    pub a: i32,
    pub b: i32,
    /// css-selectors-4 section 14.1: the `of S` clause — the index counts
    /// only the siblings matching the selector list.
    pub of_filter: Option<String>,
}

/// css-conditional-3 section 6: evaluates an @supports condition.
/// Returns None when the condition is grammatically INVALID — section 6
/// requires a grammatically-invalid @supports rule to be ignored entirely
/// ("Grammatically-invalid @supports rule is ignored") — and Some(result)
/// otherwise.
///
/// Grammar:
/// <supports-condition> = not <supports-in-parens>
///                      | <supports-in-parens> [ and <supports-in-parens> ]*
///                      | <supports-in-parens> [ or <supports-in-parens> ]*
/// <supports-in-parens> = ( <supports-condition> ) | <supports-feature>
///                      | <general-enclosed>
/// <supports-feature> = <supports-decl>
/// <supports-decl> = ( <declaration> )
pub fn eval_supports_condition(condition: &str) -> Option<bool> {
    supports_condition(condition.trim())
}

fn supports_condition(cond: &str) -> Option<bool> {
    let cond = cond.trim();
    if cond.is_empty() {
        return None;
    }
    // `not <supports-in-parens>`: "not" must be followed by a space and the
    // operand must be parenthesized.
    if cond.len() >= 4
        && cond.as_bytes()[3].is_ascii_whitespace()
        && cond[..3].eq_ignore_ascii_case("not")
    {
        let rest = cond[3..].trim();
        return supports_in_parens(rest).map(|v| !v);
    }
    // The conjunction/disjunction level: and and or must not mix at one
    // level ("Parentheses are required to mix operators").
    let and_split = split_top_level_keyword(cond, "and");
    let or_split = split_top_level_keyword(cond, "or");
    match (and_split, or_split) {
        (Some(_), Some(_)) => None,
        (Some((left, right)), None) => {
            Some(supports_condition(left)? && supports_condition(right)?)
        }
        (None, Some((left, right))) => {
            Some(supports_condition(left)? || supports_condition(right)?)
        }
        (None, None) => supports_in_parens(cond),
    }
}

/// One <supports-in-parens> term: a parenthesized condition, a declaration
/// test, a selector() function (css-conditional-4), or a general-enclosed
/// fallthrough (whose result is false).
fn supports_in_parens(term: &str) -> Option<bool> {
    let term = term.trim();
    // css-conditional-4: selector(<selector>) — supported when the selector
    // parses without the unsupported flag. The function carries its own
    // parentheses, so it is checked before the paren requirement.
    if term.len() > "selector(".len()
        && term[..9].eq_ignore_ascii_case("selector(")
    {
        if !term.ends_with(')') {
            return None;
        }
        let inner = &term["selector(".len()..term.len() - 1];
        if !balanced(inner) {
            return None;
        }
        let compound = parse_compound_selector(inner.trim());
        return Some(!compound.unsupported);
    }
    if !term.starts_with('(') {
        // "The declaration being tested must always occur within
        // parentheses" — a bare term is invalid.
        return None;
    }
    let bytes = term.as_bytes();
    let mut depth = 0i32;
    let mut close = None;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth == 0 {
                    close = Some(i);
                    break;
                }
            }
            _ => {}
        }
    }
    let close = close?;
    if close != term.len() - 1 {
        // Content after the closing parenthesis (`(a) junk`): the term is
        // not a single group, so the condition is invalid.
        return None;
    }
    let inner = term[1..close].trim();
    if inner.is_empty() {
        return None;
    }
    // A nested condition: `((a) and (b))`, `(not (a))`, extra parens.
    if let Some(result) = supports_condition(inner) {
        return Some(result);
    }
    supports_declaration(inner)
}

/// A <supports-decl>: `property: value` inside the parens. Returns None for
/// grammatically-invalid declarations (semicolons, invalid !tokens) and
/// Some(false) for well-formed declarations the engine does not accept.
fn supports_declaration(inner: &str) -> Option<bool> {
    // A top-level colon (outside any nested parens) marks a declaration.
    let bytes = inner.as_bytes();
    let mut depth = 0i32;
    let mut colon = None;
    for (i, &b) in bytes.iter().enumerate() {
        match b {
            b'(' => depth += 1,
            b')' => depth -= 1,
            b':' if depth == 0 => {
                colon = Some(i);
                break;
            }
            _ => {}
        }
    }
    let Some(colon) = colon else {
        // No colon: <general-enclosed> — recognized but false.
        return if balanced(inner) { Some(false) } else { None };
    };
    if inner.contains(';') {
        // "Declaration cannot include semicolon."
        return None;
    }
    let name = inner[..colon].trim().to_ascii_lowercase();
    let mut value = inner[colon + 1..].trim();
    // A trailing !important is allowed; any other ! token invalidates.
    if value.len() >= 10 {
        let (head, tail) = value.split_at(value.len() - 10);
        if tail.eq_ignore_ascii_case("!important") {
            value = head.trim_end();
        }
    }
    if value.contains('!') {
        return None;
    }
    if name.is_empty() {
        return None;
    }
    Some(declaration_supported(&name, value))
}

/// Whether every parenthesis in the text is balanced.
fn balanced(text: &str) -> bool {
    let mut depth = 0i32;
    for b in text.bytes() {
        match b {
            b'(' => depth += 1,
            b')' => {
                depth -= 1;
                if depth < 0 {
                    return false;
                }
            }
            _ => {}
        }
    }
    depth == 0
}

/// Splits on a case-insensitive top-level keyword occurrence (outside any
/// parens); the keyword must be space-delimited.
fn split_top_level_keyword<'a>(input: &'a str, keyword: &str) -> Option<(&'a str, &'a str)> {
    let bytes = input.as_bytes();
    let kw = keyword.as_bytes();
    let mut depth = 0i32;
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => depth += 1,
            b')' => depth -= 1,
            _ => {
                if depth == 0
                    && bytes[i].to_ascii_lowercase() == kw[0]
                    && i + kw.len() <= bytes.len()
                    && input[i..i + kw.len()].eq_ignore_ascii_case(keyword)
                {
                    // Token boundaries: `sand` never contains the `and`
                    // keyword (an ident char before), and a keyword glued
                    // to `(` is a function token (`or(`), which invalidates
                    // the condition instead of operating.
                    let before_ok = i > 0
                        && !bytes[i - 1].is_ascii_alphanumeric()
                        && bytes[i - 1] != b'-'
                        && bytes[i - 1] != b'_';
                    let after = i + kw.len();
                    let after_ok = after < bytes.len() && bytes[after].is_ascii_whitespace();
                    if before_ok && after_ok {
                        return Some((&input[..i], &input[after..]));
                    }
                }
            }
        }
        i += 1;
    }
    None
}

/// Whether the engine handles a declaration (css-conditional-3 section 6.1:
/// a processor supports a declaration when it accepts it rather than
/// discarding it as a parse error; the conservative approximation here is
/// the property being in the declaration table with a non-empty value).
fn declaration_supported(name: &str, value: &str) -> bool {
    // css-conditional-3 section 6: "the declaration is supported" — the
    // property must be known AND the value must parse for it (a bogus
    // value like display: flexgrid is not supported).
    if !crate::style::is_known_property(name) || value.is_empty() {
        return false;
    }
    // Re-run the declaration parse: an unparsed value drops the
    // declaration, which signals the unsupported value.
    let probe = format!("{}: {}", name, value);
    let decls = parse_declarations(&probe);
    decls.iter().any(|d| d.name.eq_ignore_ascii_case(name))
}


pub fn parse_inline_declarations(source: &str) -> Vec<Declaration> {
    // css-style-attr section 3: a style attribute holds a declaration list
    // with NO open brace, so a close brace is merely an invalid token and
    // does not terminate the style data.
    parse_declarations_with_mode(source, BraceMode::Inline)
}

/// Whether a `}` ends the declaration list (block context) or is skipped as
/// an invalid token (css-style-attr inline context).
#[derive(Clone, Copy, PartialEq)]
enum BraceMode {
    /// Inside a `{ ... }` declaration block: `}` closes it.
    Block,
    /// A style attribute: `}` is an invalid token; parsing continues.
    Inline,
}

fn parse_declarations(source: &str) -> Vec<Declaration> {
    parse_declarations_with_mode(source, BraceMode::Block)
}

fn parse_declarations_with_mode(source: &str, mode: BraceMode) -> Vec<Declaration> {
    let mut parser = DeclarationParser::new(source, mode);
    parser.parse_all()
}

struct Parser<'a> {
    input: &'a str,
    cursor: usize,
    order: u32,
    keyframes: Vec<KeyframesRule>,
    counter_styles: Vec<CounterStyleRule>,
    namespaces: Vec<(String, String)>,
    layers: Vec<String>,
}

impl<'a> Parser<'a> {
    fn new(input: &'a str) -> Parser<'a> {
        Parser {
            input,
            cursor: 0,
            order: 0,
            keyframes: Vec::new(),
            counter_styles: Vec::new(),
            namespaces: Vec::new(),
            layers: Vec::new(),
        }
    }

    fn parse_stylesheet(mut self) -> Stylesheet {
        let mut counter_styles = std::mem::take(&mut self.counter_styles);
        let mut namespaces = std::mem::take(&mut self.namespaces);
        let mut layers = std::mem::take(&mut self.layers);
        let rules = self.parse_rules(None, &mut counter_styles, &mut namespaces, &mut layers, None);
        Stylesheet {
            rules,
            keyframes: self.keyframes,
            counter_styles,
            namespaces,
            layers,
        }
    }

    fn parse_rules(
        &mut self,
        media: Option<String>,
        counter_styles: &mut Vec<CounterStyleRule>,
        namespaces: &mut Vec<(String, String)>,
        layers: &mut Vec<String>,
        layer: Option<usize>,
    ) -> Vec<Rule> {
        let mut rules = Vec::new();
        if std::env::var_os("OAB_LAYER_DIAG").is_some() {
            eprintln!("[layerdiag] parse_rules layer={:?} input_head={:?}", layer, &self.input[..self.input.len().min(40)]);
        }

        while self.skip_ws_and_comments() {
            if self.peek_char() == Some('@') {
                if self.peek_keyframes_at_rule() {
                    self.parse_keyframes_rule();
                    continue;
                }
                if self.peek_media_at_rule() {
                    self.parse_media_at_rule(&mut rules, media.as_deref(), counter_styles, namespaces, layers, layer);
                    continue;
                }
                if self.peek_at_rule_name_is("container") {
                    // css-contain-3: @container [name]? (condition) { rules }
                    // — the container queries' evaluation is the follow-up
                    // (the rules are accepted and skipped).
                    self.skip_at_rule();
                    continue;
                }
                if self.peek_at_rule_name_is("page") {
                    // css-page-3: @page [name]? { margin/size declarations }
                    // — the page context's box (the print rendering's page
                    // box is the follow-up; the rules are accepted).
                    self.skip_at_rule();
                    continue;
                }
                if self.peek_at_rule_name_is("layer") {
                    // css-cascade-5: @layer name[, name]*; or a block. The
                    // declaration records the names; the block parses its
                    // rules (the layer order's cascade priority is the
                    // follow-up).
                    self.cursor += 1; // '@'
                    let kw_start = self.cursor;
                    while let Some(ch) = self.peek_char() {
                        if ch.is_alphanumeric() || ch == '-' {
                            self.cursor += ch.len_utf8();
                        } else {
                            break;
                        }
                    }
                    if !self.input[kw_start..self.cursor].eq_ignore_ascii_case("layer") {
                        self.skip_at_rule();
                        continue;
                    }
                    self.skip_ws_and_comments();
            // The block form: @layer <name>? { rules } — the optional name
            // precedes the brace (css-cascade-5 section 6.4).
            let mut block_layer_name = String::new();
            if self.peek_char() != Some(';') && self.peek_char() != Some('{') {
                let name_start = self.cursor;
                while let Some(ch) = self.peek_char() {
                    if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                        self.cursor += ch.len_utf8();
                    } else {
                        break;
                    }
                }
                block_layer_name = self.input[name_start..self.cursor].trim().to_string();
                self.skip_ws_and_comments();
            }
                    if self.peek_char() == Some(';') {
                        self.cursor += 1;
                        continue;
                    }
                    if self.peek_char() == Some('{') {
                        self.cursor += 1;
                        // The block's rules inherit the layer's index and the
                        // surrounding @media condition. Extract the block
                        // first: a same-parser recursion used to consume the
                        // closing brace as part of the next selector.
                        let layer_index = layers.len();
                        layers.push(String::new());
                        let inner_css = self.consume_block_contents();
                        let mut nested = Parser {
                            input: inner_css,
                            cursor: 0,
                            order: self.order,
                            keyframes: Vec::new(),
                            namespaces: Vec::new(),
                            counter_styles: Vec::new(),
                            layers: Vec::new(),
                        };
                        let inner_rules = nested.parse_rules(
                            media.clone(),
                            counter_styles,
                            namespaces,
                            layers,
                            Some(layer_index),
                        );
                        if std::env::var_os("OAB_LAYER_DIAG").is_some() {
                            eprintln!("[layerdiag] block rules={} inner_css_len={}", inner_rules.len(), inner_css.len());
                        }
                        rules.extend(inner_rules);
                        self.order = nested.order;
                        self.keyframes.extend(nested.keyframes);
                        continue;
                    }
                    // The declaration list: the names until ';'.
                    let rest = self.consume_until(';').unwrap_or_default();
                    for name in rest.split(',') {
                        let name = name.trim().to_string();
                        if !name.is_empty() {
                            layers.push(name);
                        }
                    }
                    continue;
                }
                if self.peek_at_rule_name_is("supports") {
                    self.parse_supports_rule(
                        &mut rules,
                        media.as_deref(),
                        counter_styles,
                        namespaces,
                        layers,
                        layer,
                    );
                    continue;
                }
                if self.peek_at_rule_name_is("counter-style") {
                    if let Some(style) = self.parse_counter_style_rule() {
                        counter_styles.push(style);
                    }
                    continue;
                }
                if self.peek_at_rule_name_is("namespace") {
                    if let Some(ns) = self.parse_namespace_rule() {
                        namespaces.push(ns);
                    }
                    continue;
                }
                self.skip_at_rule();
                continue;
            }

            let Some(selectors_text) = self.consume_until('{') else {
                break;
            };
            let selectors = parse_selector_group(selectors_text);

            if self.peek_char() != Some('{') {
                break;
            }
            self.cursor += 1;

            let block = self.consume_block_contents();
            let declarations = parse_declarations(block);

            if !selectors.is_empty() && !declarations.is_empty() {
                rules.push(Rule {
                    selectors,
                    declarations,
                    order: self.order,
                    media: media.clone(),
                    layer,
                });
                self.order = self.order.saturating_add(1);
            }
        }

        rules
    }

    fn peek_media_at_rule(&self) -> bool {
        let rest = self.input[self.cursor..].as_bytes();
        if rest.is_empty() || rest[0] != b'@' {
            return false;
        }
        let keyword = b"media";
        let mut idx = 1usize;
        for &expected in keyword {
            let Some(&byte) = rest.get(idx) else {
                return false;
            };
            if byte.to_ascii_lowercase() != expected {
                return false;
            }
            idx += 1;
        }
        let after = rest.get(idx).copied().unwrap_or(b' ');
        !(after.is_ascii_alphanumeric() || after == b'-' || after == b'_')
    }

    fn peek_keyframes_at_rule(&self) -> bool {
        let rest = self.input[self.cursor..].as_bytes();
        if rest.is_empty() || rest[0] != b'@' {
            return false;
        }
        let keyword = b"keyframes";
        let mut idx = 1usize;
        for &expected in keyword {
            let Some(&byte) = rest.get(idx) else {
                return false;
            };
            if byte.to_ascii_lowercase() != expected {
                return false;
            }
            idx += 1;
        }
        let after = rest.get(idx).copied().unwrap_or(b' ');
        !(after.is_ascii_alphanumeric() || after == b'-' || after == b'_')
    }

    /// `@keyframes name { from|to|<pct>[, <pct>]* { declarations } }`. Only
    /// declarations the animation system consumes are meaningful (transform),
    /// but everything is kept so future passes can extend it.
    fn parse_keyframes_rule(&mut self) {
        self.cursor += 1; // '@'
        self.cursor += "keyframes".len();
        self.skip_ws_and_comments();
        let name_start = self.cursor;
        while let Some(ch) = self.peek_char() {
            if ch.is_whitespace() || ch == '{' {
                break;
            }
            self.cursor += ch.len_utf8();
        }
        let name = self.input[name_start..self.cursor].trim().to_string();
        self.skip_ws_and_comments();
        if self.peek_char() != Some('{') || name.is_empty() {
            self.skip_at_rule();
            return;
        }
        self.cursor += 1;
        let mut stops: Vec<(f32, Vec<Declaration>)> = Vec::new();
        loop {
            self.skip_ws_and_comments();
            match self.peek_char() {
                None => break,
                Some('}') => {
                    self.cursor += 1;
                    break;
                }
                _ => {}
            }
            // Stop selector list: `from`, `to`, percentages, comma separated.
            let selector_text = self.consume_until('{');
            let Some(selector_text) = selector_text else {
                break;
            };
            if self.peek_char() != Some('{') {
                break;
            }
            self.cursor += 1;
            let block = self.consume_block_contents();
            let declarations = parse_declarations(block);
            for token in selector_text.split(',') {
                let token = token.trim();
                let percent = match token.to_ascii_lowercase().as_str() {
                    "from" => 0.0f32,
                    "to" => 100.0f32,
                    other => match other.strip_suffix('%').and_then(|v| v.trim().parse().ok()) {
                        Some(v) => v,
                        None => continue,
                    },
                };
                stops.push((percent, declarations.clone()));
            }
            self.skip_ws_and_comments();
            if self.peek_char() == Some('}') {
                self.cursor += 1;
                break;
            }
        }
        if !name.is_empty() {
            self.keyframes.push(KeyframesRule {
                name: name.trim_start_matches('-').to_ascii_lowercase(),
                stops,
            });
        }
    }

    fn parse_media_at_rule(
        &mut self,
        out: &mut Vec<Rule>,
        outer_media: Option<&str>,
        counter_styles: &mut Vec<CounterStyleRule>,
        namespaces: &mut Vec<(String, String)>,
        layers: &mut Vec<String>,
        layer: Option<usize>,
    ) {
        if self.peek_char() != Some('@') {
            return;
        }
        self.cursor += 1;
        // css-conditional-3 section 5: whitespace is optional where not
        // required for tokenization — `@media(min-width: 500px)` must keep
        // its whole condition. A word-scan stops at the first space INSIDE
        // the query (after `min-width:`), so consume exactly
        // the `media` keyword (peek_media_at_rule verified it).
        self.cursor += "media".len();
        self.skip_ws_and_comments();

        let Some(media_text) = self.consume_until('{') else {
            return;
        };
        if self.peek_char() != Some('{') {
            return;
        }
        self.cursor += 1;

        let inner_css = self.consume_block_contents();
        let inner_media = media_text.trim();
        let combined = match outer_media {
            Some(outer) if !outer.is_empty() => format!("{outer} and {inner_media}"),
            _ => inner_media.to_owned(),
        };

        let mut nested = Parser {
            input: inner_css,
            cursor: 0,
            order: self.order,
            keyframes: Vec::new(),
            namespaces: Vec::new(),
            counter_styles: Vec::new(),
            layers: Vec::new(),
        };
        out.extend(nested.parse_rules(Some(combined), counter_styles, namespaces, layers, layer));
        self.order = nested.order;
        self.keyframes.extend(nested.keyframes);
    }

    fn skip_ws_and_comments(&mut self) -> bool {
        let mut progressed = false;
        loop {
            let before = self.cursor;
            self.skip_whitespace();
            self.skip_comment();
            if self.cursor == before {
                break;
            }
            progressed = true;
        }
        self.cursor < self.input.len() || progressed
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek_char() {
            if !ch.is_whitespace() {
                break;
            }
            self.cursor += ch.len_utf8();
        }
    }

    fn skip_comment(&mut self) {
        if !self.input[self.cursor..].starts_with("/*") {
            return;
        }
        self.cursor += 2;
        if let Some(end) = self.input[self.cursor..].find("*/") {
            self.cursor += end + 2;
        } else {
            self.cursor = self.input.len();
        }
    }

    /// Whether the upcoming at-rule has the given name (peek without
    /// consuming).
    fn peek_at_rule_name_is(&mut self, want: &str) -> bool {
        if self.peek_char() != Some('@') {
            return false;
        }
        let mut probe = self.cursor + 1;
        while probe < self.input.len() {
            let ch = self.input[probe..].chars().next().unwrap();
            if !ch.is_alphanumeric() && ch != '-' {
                break;
            }
            probe += ch.len_utf8();
        }
        self.input[self.cursor + 1..probe].eq_ignore_ascii_case(want)
    }

    /// css-conditional-3 section 3: `@supports <condition> { rules }`.
    /// The condition: `(property: value)` leaf conditions combined with
    /// `and` / `or`, optionally `not`-prefixed. A leaf holds when the
    /// engine's declaration table handles the property (a conservative
    /// subset: the known properties parse their values).
    fn parse_supports_rule(
        &mut self,
        rules: &mut Vec<Rule>,
        outer_media: Option<&str>,
        counter_styles: &mut Vec<CounterStyleRule>,
        namespaces: &mut Vec<(String, String)>,
        layers: &mut Vec<String>,
        layer: Option<usize>,
    ) {
        self.cursor += 1; // '@'
        let kw_start = self.cursor;
        while let Some(ch) = self.peek_char() {
            if ch.is_alphanumeric() || ch == '-' {
                self.cursor += ch.len_utf8();
            } else {
                break;
            }
        }
        if !self.input[kw_start..self.cursor].eq_ignore_ascii_case("supports") {
            self.skip_at_rule();
            return;
        }
        self.skip_ws_and_comments();
        // The condition text: everything until the block's '{'.
        let Some(condition) = self.consume_until('{') else {
            return;
        };
        let condition = condition.trim();
        let holds = match eval_supports_condition(condition) {
            Some(result) => result,
            // css-conditional-3 section 6: a grammatically-invalid
            // condition invalidates the whole rule — the block is ignored.
            None => {
                self.skip_block();
                return;
            }
        };
        if !holds {
            self.skip_block();
            return;
        }
        // Consume the block and parse only its contents. Parsing in the
        // outer parser used to run straight past the closing brace, so the
        // next top-level rule was swallowed by the following statement.
        if self.peek_char() != Some('{') {
            return;
        }
        self.cursor += 1;
        let inner_css = self.consume_block_contents();
        let mut nested = Parser {
            input: inner_css,
            cursor: 0,
            order: self.order,
            keyframes: Vec::new(),
            namespaces: Vec::new(),
            counter_styles: Vec::new(),
            layers: Vec::new(),
        };
        // css-conditional-3 section 2: a rule inside both an @media and an
        // @supports block applies only when both conditions hold, so the
        // outer media condition is carried into the nested rules.
        let inner = nested.parse_rules(
            outer_media.map(str::to_owned),
            counter_styles,
            namespaces,
            layers,
            layer,
        );
        rules.extend(inner);
        self.order = nested.order;
        self.keyframes.extend(nested.keyframes);
    }

    /// Skips one balanced `{ ... }` block (after its opening brace).
    fn skip_block(&mut self) {
        let mut depth = 0i32;
        while let Some(ch) = self.peek_char() {
            self.cursor += ch.len_utf8();
            match ch {
                '{' => depth += 1,
                '}' => {
                    depth -= 1;
                    if depth == 0 {
                        return;
                    }
                }
                _ => {}
            }
        }
    }

    /// css-namespaces: parses `@namespace prefix? url;` (the url may be
    /// quoted or url(...)).
    fn parse_namespace_rule(&mut self) -> Option<(String, String)> {
        self.cursor += 1; // '@'
        let kw_start = self.cursor;
        while let Some(ch) = self.peek_char() {
            if ch.is_alphanumeric() || ch == '-' {
                self.cursor += ch.len_utf8();
            } else {
                break;
            }
        }
        if !self.input[kw_start..self.cursor].eq_ignore_ascii_case("namespace") {
            if std::env::var_os("OAB_CSS_DEBUG").is_some() {
                std::eprintln!("NSDBG kw mismatch kw={:?}", &self.input[kw_start..self.cursor]);
            }
            self.skip_at_rule();
            return None;
        }
        self.skip_ws_and_comments();
        // The optional prefix (an identifier followed by a non-semicolon).
        let mut prefix = String::new();
        let save = self.cursor;
        let mut name_end = self.cursor;
        while let Some(ch) = self.peek_char() {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                name_end += ch.len_utf8();
                self.cursor += ch.len_utf8();
            } else {
                break;
            }
        }
        self.skip_ws_and_comments();
        if self.peek_char() == Some(';') {
            // @namespace url; — the default namespace (the url is the value).
            let url = self.input[save..name_end].trim().to_string();
            self.cursor += 1;
            return Some((String::new(), url));
        }
        if name_end > save {
            prefix = self.input[save..name_end].to_string();
        } else {
            self.cursor = save;
        }
        self.skip_ws_and_comments();
        // The url: quoted or url(...).
        let mut uri = String::new();
        if let Some(rest) = self.input[self.cursor..].strip_prefix("url(") {
            if let Some(close) = rest.find(')') {
                uri = rest[..close]
                    .trim()
                    .trim_matches('"')
                    .trim_matches('\'')
                    .to_string();
                self.cursor += close + 1;
            }
        } else if let Some(quoted) = self.input[self.cursor..].strip_prefix('"') {
            if let Some(end) = quoted.find('"') {
                uri = quoted[..end].to_string();
                self.cursor += end + 2;
            }
        } else if let Some(quoted) = self.input[self.cursor..].strip_prefix('\'') {
            if let Some(end) = quoted.find('\'') {
                uri = quoted[..end].to_string();
                self.cursor += end + 2;
            }
        }
        self.skip_ws_and_comments();
        if self.peek_char() == Some(';') {
            self.cursor += 1;
        }
        if std::env::var_os("OAB_CSS_DEBUG").is_some() {
            std::eprintln!("NSDBG parsed prefix={:?} uri={:?}", prefix, uri);
        }
        Some((prefix, uri))
    }

    /// css-counter-styles-3 section 6: parses one @counter-style block.
    fn parse_counter_style_rule(&mut self) -> Option<CounterStyleRule> {
        self.cursor += 1; // '@'
        while let Some(ch) = self.peek_char() {
            if ch.is_alphanumeric() || ch == '-' {
                self.cursor += ch.len_utf8();
            } else {
                break;
            }
        }
        self.skip_ws_and_comments();
        let style_name_start = self.cursor;
        // The style's NAME: an identifier between the keyword and the block.
        while let Some(ch) = self.peek_char() {
            if ch.is_alphanumeric() || ch == '-' || ch == '_' {
                self.cursor += ch.len_utf8();
            } else {
                break;
            }
        }
        self.skip_ws_and_comments();
        let name = self.input[style_name_start..self.cursor].trim().to_string();
        if self.peek_char() != Some('{') || name.is_empty() {
            self.skip_at_rule();
            return None;
        }
        self.cursor += 1; // '{'
        let mut rule = CounterStyleRule {
            name,
            system: "symbolic".to_owned(),
            ..Default::default()
        };
        loop {
            self.skip_ws_and_comments();
            match self.peek_char() {
                Some('}') => {
                    self.cursor += 1;
                    break;
                }
                None => break,
                Some(';') => {
                    self.cursor += 1;
                }
                Some(_) => {
                    // The descriptor: name: value;
                    let desc_start = self.cursor;
                    while let Some(ch) = self.peek_char() {
                        if ch == ':' {
                            break;
                        }
                        self.cursor += ch.len_utf8();
                    }
                    let desc = self.input[desc_start..self.cursor].trim().to_ascii_lowercase();
                    self.cursor += 1; // ':'
                    self.skip_ws_and_comments();
                    let val_start = self.cursor;
                    while let Some(ch) = self.peek_char() {
                        if ch == ';' || ch == '}' {
                            break;
                        }
                        self.cursor += ch.len_utf8();
                    }
                    let value = self.input[val_start..self.cursor].trim().to_string();
                    match desc.as_str() {
                        "system" => rule.system = value.to_ascii_lowercase(),
                        "symbols" => {
                            // The quoted symbol strings (the char-based walk:
                            // the multi-byte UTF-8 symbols must survive).
                            let mut symbols: Vec<String> = Vec::new();
                            let chars: Vec<char> = value.chars().collect();
                            let mut i = 0usize;
                            while i < chars.len() {
                                let c = chars[i];
                                if c == '"' || c == '\'' {
                                    let quote = c;
                                    i += 1;
                                    let mut sym = String::new();
                                    while i < chars.len() && chars[i] != quote {
                                        if chars[i] == '\\' && i + 1 < chars.len() {
                                            i += 1;
                                        }
                                        sym.push(chars[i]);
                                        i += 1;
                                    }
                                    i += 1;
                                    symbols.push(sym);
                                }
                                i += 1;
                            }
                            rule.symbols = symbols;
                        }
                        "prefix" => {
                            rule.prefix = value.trim_matches('"').to_owned();
                        }
                        "suffix" => {
                            rule.suffix = value.trim_matches('"').to_owned();
                        }
                        _ => {}
                    }
                }
            }
        }
        Some(rule)
    }

    fn skip_at_rule(&mut self) {
        if self.peek_char() != Some('@') {
            return;
        }

        while let Some(ch) = self.peek_char() {
            self.cursor += ch.len_utf8();
            if ch == ';' {
                return;
            }
            if ch == '{' {
                self.skip_balanced_block();
                return;
            }
        }
    }

    fn skip_balanced_block(&mut self) {
        let mut depth = 1usize;
        while self.cursor < self.input.len() {
            if self.input[self.cursor..].starts_with("/*") {
                self.skip_comment();
                continue;
            }

            let Some(ch) = self.peek_char() else { break };
            self.cursor += ch.len_utf8();
            match ch {
                '{' => depth = depth.saturating_add(1),
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return;
                    }
                }
                '"' | '\'' => {
                    self.skip_quoted_string(ch);
                }
                _ => {}
            }
        }
    }

    fn skip_quoted_string(&mut self, quote: char) {
        while let Some(ch) = self.peek_char() {
            self.cursor += ch.len_utf8();
            if ch == '\\' {
                if let Some(next) = self.peek_char() {
                    self.cursor += next.len_utf8();
                }
                continue;
            }
            if ch == quote {
                return;
            }
        }
    }

    fn consume_until(&mut self, delimiter: char) -> Option<&'a str> {
        let start = self.cursor;
        while let Some(ch) = self.peek_char() {
            if ch == delimiter {
                return Some(self.input[start..self.cursor].trim());
            }
            if ch == '/' && self.input[self.cursor..].starts_with("/*") {
                self.skip_comment();
                continue;
            }
            self.cursor += ch.len_utf8();
        }
        None
    }

    fn consume_block_contents(&mut self) -> &'a str {
        let start = self.cursor;
        let mut depth = 1usize;
        while let Some(ch) = self.peek_char() {
            if ch == '/' && self.input[self.cursor..].starts_with("/*") {
                self.skip_comment();
                continue;
            }

            // css-syntax-3: a backslash escapes the next character — the
            // acid2's `error: \}; background: yellow;` carries a literal '}'
            // inside the declaration value, which must never close the
            // block (the rule's real '}' comes after `background: yellow;`).
            if ch == '\\' {
                self.cursor += 1;
                if let Some(esc) = self.peek_char() {
                    self.cursor += esc.len_utf8();
                }
                continue;
            }

            self.cursor += ch.len_utf8();
            match ch {
                '{' => depth = depth.saturating_add(1),
                '}' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        let end = self.cursor - 1;
                        return self.input[start..end].trim();
                    }
                }
                '"' | '\'' => self.skip_quoted_string(ch),
                _ => {}
            }
        }

        self.input[start..].trim()
    }

    fn peek_char(&self) -> Option<char> {
        self.input[self.cursor..].chars().next()
    }
}

fn parse_selector_group(input: &str) -> Vec<Selector> {
    // css-selectors-4: the logical combinations carry commas inside their
    // arguments, so the group split balances parens.
    let mut groups: Vec<&str> = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    for (offset, ch) in input.char_indices() {
        match ch {
            '(' => depth += 1,
            ')' => depth -= 1,
            ',' if depth == 0 => {
                groups.push(&input[start..offset]);
                start = offset + 1;
            }
            _ => {}
        }
    }
    groups.push(&input[start..]);
    groups
        .into_iter()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(parse_selector)
        .collect()
}

fn parse_selector(selector: &str) -> Selector {
    // css-selectors-3 section 8: the four combinators tokenize around the
    // compound selectors (+/~ need padding like >).
    let padded = {
        let mut out = String::with_capacity(selector.len() + 8);
        let mut prev_ws = true;
        let chars: Vec<char> = selector.chars().collect();
        let mut i = 0;
        let mut in_quote: Option<char> = None;
        let mut escaped = false;
        while i < chars.len() {
            let ch = chars[i];
            if escaped {
                escaped = false;
                out.push(ch);
                i += 1;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                out.push(ch);
                i += 1;
                continue;
            }
            if let Some(q) = in_quote {
                if ch == q { in_quote = None; }
                out.push(ch);
                i += 1;
                continue;
            }
            if ch == '\u{22}' || ch == '\u{27}' {
                in_quote = Some(ch);
                out.push(ch);
                i += 1;
                continue;
            }
            let is_comb = ch == '>' || ch == '+' || ch == '~';
            // "+" also appears inside nth-child(2n+1) — only a top-level
            // combinator has whitespace (or string start) on its left. The
            // child/sibling combinators (`>`, `~`) never appear inside a
            // functional pseudo's arguments, so they pad UNCONDITIONALLY:
            // the standard glue form `.a>div` must tokenize like `.a > div`.
            // "+" also appears inside nth-child(2n+1) — only a top-level
            // combinator has whitespace (or string start) on its left. The
            // child/sibling combinators (`>`, `~`) never appear inside a
            // functional pseudo's arguments, so they pad UNCONDITIONALLY:
            // the standard glue form `.a>div` must tokenize like
            // `.a > div` — EXCEPT `~=` (the attribute operator, the acid2's
            // [class~=one]), which must stay glued to its '='.
            let tilde_attr = ch == '~'
                && chars.get(i + 1).map(|c| *c == '=').unwrap_or(false);
            if is_comb && (prev_ws || ch != '+') && !tilde_attr {
                out.push(' ');
                out.push(ch);
                out.push(' ');
                prev_ws = true;
                i += 1;
                continue;
            }
            out.push(ch);
            prev_ws = ch.is_whitespace() || ch == '>';
            i += 1;
        }
        out
    };
    let tokens = split_top_level_whitespace(&padded);
    let mut parts = Vec::new();
    let mut combinators = Vec::new();
    let mut pending = Combinator::Descendant;
    for token in tokens {
        match token {
            ">" => pending = Combinator::Child,
            "+" => pending = Combinator::NextSibling,
            "~" => pending = Combinator::SubsequentSibling,
            t => {
                // A compound glued to a following "+" ("#x+y") splits here:
                // handle the attached tail combinator.
                parts.push(parse_compound_selector(t));
                if !parts.is_empty() && combinators.len() < parts.len() - 1 {
                    combinators.push(pending);
                }
                pending = Combinator::Descendant;
            }
        }
    }
    Selector {
        parts,
        combinators,
    }
}

/// Splits on whitespace runs OUTSIDE parentheses: the css-selectors-4
/// logical combinations carry commas and spaces inside their arguments.
fn split_top_level_whitespace(input: &str) -> Vec<&str> {
    let mut parts: Vec<&str> = Vec::new();
    let mut depth = 0i32;
    let mut start = 0usize;
    // css-selectors-3: quoted strings survive tokenization - the
    // attribute value [class="second two"] carries a space inside
    // the quotes that is NOT a combinator separator.
    let mut quote: Option<char> = None;
    let mut escaped = false;
    for (offset, ch) in input.char_indices() {
        match ch {
            _ if escaped => {
                escaped = false;
            }
            '\\' if quote.is_none() => {
                escaped = true;
            }
            c if Some(c) == quote => quote = None,
c if quote.is_none() && (c == '\u{22}' || c == '\u{27}') => quote = Some(c),
            '(' if quote.is_none() => depth += 1,
            ')' if quote.is_none() => depth -= 1,
            c if c.is_whitespace() && depth == 0 && quote.is_none() && !escaped => {
                if start < offset {
                    parts.push(&input[start..offset]);
                }
                start = offset + 1;
            }
            _ => {}
        }
    }
    if start < input.len() {
        parts.push(&input[start..]);
    }
    parts
}

pub(crate) fn parse_compound_selector(mut input: &str) -> CompoundSelector {
    let mut selector = CompoundSelector::default();
    input = input.trim();

    let tag_end = input
        .find(|ch: char| matches!(ch, '.' | '#' | ':' | '['))
        .unwrap_or(input.len());
    let tag = input[..tag_end].trim();
    // css-namespaces: a prefixed type selector 'ns|elem' — the HTML
    // documents place every element in no namespace, so the prefix is
    // stripped (the matching ignores it; the declared namespaces record
    // the URIs).
    let tag = match tag.split_once('|') {
        Some((_prefix, elem)) => elem,
        None => tag,
    };
    if !tag.is_empty() && tag != "*" {
        selector.tag = Some(tag.to_ascii_lowercase());
    }
    input = &input[tag_end..];

    while !input.is_empty() {
        let mut chars = input.chars();
        let Some(prefix) = chars.next() else { break };
        match prefix {
            '.' => {
                let (name, rest) = split_simple_name(chars.as_str());
                if !name.is_empty() {
                    selector.classes.push(name.to_owned());
                }
                input = rest;
            }
            '#' => {
                let (name, rest) = split_simple_name(chars.as_str());
                if !name.is_empty() {
                    selector.id = Some(name.to_owned());
                }
                input = rest;
            }
            ':' => {
                let mut rest = chars.as_str();
                let is_pseudo_element = rest.starts_with(':');
                if is_pseudo_element {
                    rest = rest.strip_prefix(':').unwrap_or(rest);
                }

                let (name, after_name) = split_pseudo_name(rest);
                // ::before / ::after (and the single-colon legacy forms) are
                // first-class pseudo elements now; other pseudo elements stay
                // unsupported.
                if matches!(name, "before" | "after") {
                    if after_name.starts_with('(') {
                        // functional forms like :before(...) are invalid
                        selector.unsupported = true;
                        break;
                    }
                    selector.pseudo_element = Some(if name == "before" {
                        PseudoElement::Before
                    } else {
                        PseudoElement::After
                    });
                    input = after_name;
                    continue;
                }
                if name.is_empty() || is_pseudo_element {
                    selector.unsupported = true;
                    break;
                }

                if let Some(args) = after_name.strip_prefix('(') {
                    // css-selectors-4: the logical combinations nest, so the
                    // argument scan balances parens (a flat find(')') would
                    // cut at the innermost close).
                    let (arg_text_balanced, rest_balanced) = match name {
                        "is" | "where" | "not" => {
                            let mut depth = 1i32;
                            let mut close = None;
                            for (offset, ch) in args.char_indices() {
                                match ch {
                                    '(' => depth += 1,
                                    ')' => {
                                        depth -= 1;
                                        if depth == 0 {
                                            close = Some(offset);
                                            break;
                                        }
                                    }
                                    _ => {}
                                }
                            }
                            match close {
                                Some(offset) => (
                                    args[..offset].trim().to_owned(),
                                    args[offset + 1..].trim_start(),
                                ),
                                None => {
                                    selector.unsupported = true;
                                    break;
                                }
                            }
                        }
                        _ => match args.find(')') {
                            Some(offset) => {
                                (args[..offset].trim().to_owned(), args[offset + 1..].trim_start())
                            }
                            None => {
                                selector.unsupported = true;
                                break;
                            }
                        },
                    };
                    let arg_text: &str = &arg_text_balanced;
                    let remaining = rest_balanced;
                    if matches!(name, "is" | "where" | "not") {
                        // css-selectors-4 sections 3.1/4.3: a compound
                        // selector list (the combinators inside the
                        // arguments stay unsupported).
                        let mut parts: Vec<CompoundSelector> = Vec::new();
                        let mut ok = !arg_text.is_empty();
                        for part in arg_text.split(',') {
                            let part = part.trim();
                            if part.is_empty() {
                                ok = false;
                                break;
                            }
                            let compound = parse_compound_selector(part);
                            if compound.unsupported {
                                ok = false;
                                break;
                            }
                            parts.push(compound);
                        }
                        if !ok {
                            selector.unsupported = true;
                            break;
                        }
                        selector.pseudo_classes.push(match name {
                            "is" => PseudoClass::Is(parts),
                            "where" => PseudoClass::Where(parts),
                            _ => PseudoClass::Not(parts),
                        });
                        input = remaining;
                    } else if name == "nth-child" {
                        let Some(pattern) = parse_nth_child_pattern(arg_text) else {
                            selector.unsupported = true;
                            break;
                        };
                        selector.pseudo_classes.push(PseudoClass::NthChild(pattern));
                        input = remaining;
                    } else if name == "nth-last-child" {
                        // css-selectors-3 section 6.6.4: the index counts
                        // from the end.
                        let Some(pattern) = parse_nth_child_pattern(arg_text) else {
                            selector.unsupported = true;
                            break;
                        };
                        selector
                            .pseudo_classes
                            .push(PseudoClass::NthLastChild(pattern));
                        input = remaining;
                    } else if name == "nth-of-type" {
                        // css-selectors-3 section 6.6.5: the of-type index.
                        let Some(pattern) = parse_nth_child_pattern(arg_text) else {
                            selector.unsupported = true;
                            break;
                        };
                        selector.pseudo_classes.push(PseudoClass::NthOfType(pattern));
                        input = remaining;
                    } else if name == "nth-last-of-type" {
                        let Some(pattern) = parse_nth_child_pattern(arg_text) else {
                            selector.unsupported = true;
                            break;
                        };
                        selector
                            .pseudo_classes
                            .push(PseudoClass::NthLastOfType(pattern));
                        input = remaining;
                        } else if name == "lang" {
                            // css-selectors-4 section 3.5: :lang(codes).
                            let code = arg_text.trim().to_ascii_lowercase();
                            if !code.is_empty() {
                                selector
                                    .pseudo_classes
                                    .push(PseudoClass::Lang(code));
                                input = remaining;
                            } else {
                                selector.unsupported = true;
                                break;
                            }
                        } else if name == "has" {
                            // css-selectors-4 section 4.6: :has(rel sel) —
                            // the leading '>' makes it a child relationship.
                            let arg = arg_text.trim();
                            let (child_rel, sel_text) = match arg.strip_prefix('>') {
                                Some(rest) => (true, rest.trim()),
                                None => (false, arg),
                            };
                            let parts: Vec<CompoundSelector> = sel_text
                                .split(',')
                                .filter_map(|s| {
                                    let cs = parse_compound_selector(s.trim());
                                    if cs.unsupported {
                                        None
                                    } else {
                                        Some(cs)
                                    }
                                })
                                .collect();
                            if parts.is_empty() {
                                selector.unsupported = true;
                                break;
                            }
                            selector.pseudo_classes.push(if child_rel {
                                PseudoClass::HasChild(parts)
                            } else {
                                PseudoClass::HasDescendant(parts)
                            });
                            input = remaining;
                        } else if let Some(pseudo) =
                            parse_functional_pseudo(name, arg_text)
                        {
                            selector.pseudo_classes.push(pseudo);
                            input = remaining;
                        } else {
                        selector.unsupported = true;
                        break;
                    }
                } else if let Some(pseudo) = parse_pseudo_class(name) {
                    selector.pseudo_classes.push(pseudo);
                    input = after_name;
                } else {
                    selector.unsupported = true;
                    break;
                }
            }
            '[' => {
                let (attr, rest) = split_until(input, ']');
                if let Some(attr) = attr.strip_prefix('[') {
                    if let Some(sel) = parse_attribute_selector(attr) {
                        selector.attributes.push(sel);
                    }
                }
                input = rest;
            }
            _ => break,
        }
    }

    selector
}

fn split_simple_name(input: &str) -> (&str, &str) {
    let end = input
        .find(|ch: char| matches!(ch, '.' | '#' | ':' | '['))
        .unwrap_or(input.len());
    (input[..end].trim(), &input[end..])
}

fn split_pseudo_name(input: &str) -> (&str, &str) {
    let end = input
        .find(|ch: char| matches!(ch, '.' | '#' | ':' | '[' | '('))
        .unwrap_or(input.len());
    (input[..end].trim(), &input[end..])
}

fn split_until(input: &str, delimiter: char) -> (&str, &str) {
    let Some(end) = input.find(delimiter) else {
        return (input, "");
    };
    // The part BEFORE the delimiter (the caller strips its own opening
    // bracket; including the delimiter leaked it into the name —
    // `[title]` parsed as the name "title]").
    (&input[..end], &input[end + 1..])
}

fn parse_attribute_selector(input: &str) -> Option<AttributeSelector> {
    let mut rest = input.trim();
    if rest.is_empty() {
        return None;
    }

    // The name ends at whitespace or the first operator character.
    let name_end = rest
        .find(|ch: char| {
            ch.is_whitespace()
                || ch == '='
                || ch == '^'
                || ch == '$'
                || ch == '*'
                || ch == '~'
                || ch == '|'
        })
        .unwrap_or(rest.len());
    let name = rest[..name_end].trim().to_ascii_lowercase();
    rest = rest[name_end..].trim_start();

    if name.is_empty() {
        return None;
    }

    // css-selectors-3 section 6.3: the match operators [^=$=*~=|]=.
    let match_op = if rest.starts_with("^=") {
        rest = &rest[2..];
        AttrMatch::Prefix
    } else if rest.starts_with("$=") {
        rest = &rest[2..];
        AttrMatch::Suffix
    } else if rest.starts_with("*=") {
        rest = &rest[2..];
        AttrMatch::Substring
    } else if rest.starts_with("~=") {
        rest = &rest[2..];
        AttrMatch::Word
    } else if rest.starts_with("|=") {
        rest = &rest[2..];
        AttrMatch::Hyphen
    } else if rest.starts_with('=') {
        rest = &rest[1..];
        AttrMatch::Exact
    } else {
        // [attr] — presence only.
        return Some(AttributeSelector { name, value: None, match_op: AttrMatch::Exact });
    };

    let (value, remaining) = parse_attribute_value(rest);
    let value = value.map(|v| {
        // css-selectors-3: unescape backslash escapes in the value
        // (the unquoted form [class=second\ two] keeps the space as
        // a literal after dropping the backslash).
        let mut out = String::with_capacity(v.len());
        let mut escaped = false;
        for ch in v.chars() {
            if escaped {
                out.push(ch);
                escaped = false;
                continue;
            }
            if ch == '\\' {
                escaped = true;
                continue;
            }
            out.push(ch);
        }
        out
    });
    let _ = remaining;
    Some(AttributeSelector { name, value, match_op })
}

fn parse_attribute_value(input: &str) -> (Option<&str>, &str) {
    let mut rest = input.trim_start();
    if rest.is_empty() {
        return (None, rest);
    }

    let quote = match rest.chars().next() {
        Some('\'') => Some('\''),
        Some('"') => Some('"'),
        _ => None,
    };

    if let Some(quote) = quote {
        rest = &rest[1..];
        let end = rest.find(quote).unwrap_or(rest.len());
        let value = &rest[..end];
        let rest = rest.get(end + 1..).unwrap_or("");
        return (Some(value), rest);
    }

    // css-selectors-3: an unquoted value may carry escaped characters
    // (e.g. [class=second\ two] escapes the space) - a backslash
    // escapes the next character and the scan continues past it.
    let mut end = rest.len();
    let mut escaped = false;
    for (idx, ch) in rest.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        if ch == '\\' {
            escaped = true;
            continue;
        }
        if ch.is_whitespace() || ch == ']' {
            end = idx;
            break;
        }
    }
    (Some(&rest[..end]), &rest[end..])
}

fn parse_pseudo_class(name: &str) -> Option<PseudoClass> {
    match name {
            "any-link" | "link" => Some(PseudoClass::Link),
                    "visited" => Some(PseudoClass::Visited),
        "hover" => Some(PseudoClass::Hover),
        "root" => Some(PseudoClass::Root),
        "disabled" => Some(PseudoClass::Disabled),
        "enabled" => Some(PseudoClass::Enabled),
        "checked" => Some(PseudoClass::Checked),
        "default" => Some(PseudoClass::Default),
        "required" => Some(PseudoClass::Required),
        "optional" => Some(PseudoClass::Optional),
        "read-only" => Some(PseudoClass::ReadOnly),
        "read-write" => Some(PseudoClass::ReadWrite),
        "valid" => Some(PseudoClass::Valid),
        "invalid" => Some(PseudoClass::Invalid),
        "open" => Some(PseudoClass::Open),
        "indeterminate" => Some(PseudoClass::Indeterminate),
        "placeholder-shown" => Some(PseudoClass::PlaceholderShown),
        "modal" => Some(PseudoClass::Modal),
        // css-selectors-4 section 5.3.
        "empty" => Some(PseudoClass::Empty),
        // css-selectors-4 section 8: the state-dependent pseudo-classes the
        // engine's interactivity model leaves false.
        "target" => Some(PseudoClass::Target),
        "focus" | "focus-visible" | "focus-within" => Some(PseudoClass::Focus),
        // css-selectors-4 section 9: :scope — the scoping root; the engine's
        // flat scope makes the html element the scope.
        "scope" => Some(PseudoClass::Scope),
        // :heading without an argument is valid (matches any heading); the
        // argument form is routed through parse_functional_pseudo.
        "heading" => Some(PseudoClass::Heading(None)),
        // css-selectors-3 section 6.6: the child-index pseudo-classes.
        "first-child" => Some(PseudoClass::NthChild(NthChildPattern { a: 0, b: 1, of_filter: None })),
        "last-child" => Some(PseudoClass::NthLastChild(NthChildPattern { a: 0, b: 1, of_filter: None })),
        "only-child" => Some(PseudoClass::OnlyChild),
        "first-of-type" => Some(PseudoClass::NthOfType(NthChildPattern { a: 0, b: 1, of_filter: None })),
        "last-of-type" => Some(PseudoClass::NthLastOfType(NthChildPattern { a: 0, b: 1, of_filter: None })),
        "only-of-type" => Some(PseudoClass::OnlyOfType),
        _ => None,
    }
}

// Parses the argument of a functional pseudo-class. `name` is the bare name
// (e.g. "heading"); the text is the inside of the parentheses.
fn parse_functional_pseudo(name: &str, arg_text: &str) -> Option<PseudoClass> {
    match name {
        "heading" => {
            // :heading matches h1..h6; :heading(n) restricts to that level.
            let arg = arg_text.trim();
            if arg.is_empty() {
                return Some(PseudoClass::Heading(None));
            }
            let level: u8 = arg.parse().ok()?;
            if !(1..=6).contains(&level) {
                return None;
            }
            Some(PseudoClass::Heading(Some(level)))
        }
        "dir" => {
            let arg = arg_text.trim().to_ascii_lowercase();
            match arg.as_str() {
                "ltr" => Some(PseudoClass::Dir(DirValue::Ltr)),
                "rtl" => Some(PseudoClass::Dir(DirValue::Rtl)),
                _ => None,
            }
        }
        _ => None,
    }
}

fn parse_nth_child_pattern(input: &str) -> Option<NthChildPattern> {
    if std::env::var_os("OAB_NTH_DIAG").is_some() {
        eprintln!("[nthdiag] parse input={:?}", input);
    }
    // css-selectors-4 section 14.1: `nth-child(An+B of S)` — the clause
    // after the top-level ` of ` is the sibling filter selector list.
    let (pattern_text, of_filter) = match input.to_ascii_lowercase().find(" of ") {
        Some(idx) => {
            let head = &input[..idx];
            let tail = &input[idx + 4..];
            if tail.trim().is_empty() {
                return None;
            }
            (head, Some(tail.trim().to_string()))
        }
        None => (input, None),
    };
    let normalized = pattern_text.chars().filter(|ch| !ch.is_whitespace()).collect::<String>();
    let value = normalized.to_ascii_lowercase();
    if value.is_empty() {
        return None;
    }
    if value == "odd" {
        return Some(NthChildPattern { a: 2, b: 1, of_filter });
    }
    if value == "even" {
        return Some(NthChildPattern { a: 2, b: 0, of_filter });
    }

    if let Some(n_idx) = value.find('n') {
        let (a_part, b_part) = value.split_at(n_idx);
        let b_part = &b_part[1..];

        let a = if a_part.is_empty() || a_part == "+" {
            1
        } else if a_part == "-" {
            -1
        } else {
            a_part.parse::<i32>().ok()?
        };

        let b = if b_part.is_empty() {
            0
        } else {
            b_part.parse::<i32>().ok()?
        };

        return Some(NthChildPattern { a, b, of_filter });
    }

    let b = value.parse::<i32>().ok()?;
    Some(NthChildPattern { a: 0, b, of_filter })
}

struct DeclarationParser<'a> {
    input: &'a str,
    cursor: usize,
    mode: BraceMode,
}

impl<'a> DeclarationParser<'a> {
    fn new(input: &'a str, mode: BraceMode) -> DeclarationParser<'a> {
        DeclarationParser { input, cursor: 0, mode }
    }

    fn parse_all(&mut self) -> Vec<Declaration> {
        let mut declarations = Vec::new();

        while self.skip_ws_and_comments() {
            if self.peek_char() == Some('}') {
                if self.mode == BraceMode::Block {
                    return declarations;
                }
                // css-style-attr section 3: in a style attribute the close
                // brace is an invalid token, not the end of the data — skip
                // it and keep parsing.
                self.cursor += 1;
                continue;
            }

            let Some(name) = self.consume_name() else {
                if self.mode == BraceMode::Inline {
                    // An unparsable token (e.g. a stray `{`): skip it so a
                    // malformed fragment cannot abort the whole attribute.
                    self.cursor += 1;
                    continue;
                }
                break;
            };
            self.skip_ws_and_comments();

            if self.peek_char() != Some(':') {
                self.consume_until(';');
                continue;
            }
            self.cursor += 1;

            let value = self.consume_value();
            if !name.is_empty() && !value.is_empty() {
                // css-cascade-5: the !important suffix sets the flag.
                let mut important = false;
                let mut final_value = value.clone();
                if let Some(pos) = value.to_ascii_lowercase().find("!important") {
                    final_value = value[..pos].trim().to_string();
                    important = true;
                }
                declarations.push(Declaration { name, value: final_value, important });
            }

            self.skip_ws_and_comments();
            if self.peek_char() == Some(';') {
                self.cursor += 1;
            }
        }

        declarations
    }

    fn skip_ws_and_comments(&mut self) -> bool {
        let mut progressed = false;
        loop {
            let before = self.cursor;
            self.skip_whitespace();
            self.skip_comment();
            if self.cursor == before {
                break;
            }
            progressed = true;
        }
        self.cursor < self.input.len() || progressed
    }

    fn skip_whitespace(&mut self) {
        while let Some(ch) = self.peek_char() {
            if !ch.is_whitespace() {
                break;
            }
            self.cursor += ch.len_utf8();
        }
    }

    fn skip_comment(&mut self) {
        if !self.input[self.cursor..].starts_with("/*") {
            return;
        }
        self.cursor += 2;
        if let Some(end) = self.input[self.cursor..].find("*/") {
            self.cursor += end + 2;
        } else {
            self.cursor = self.input.len();
        }
    }

    fn consume_name(&mut self) -> Option<String> {
        self.skip_ws_and_comments();
        // css-syntax-3 section 2.1: the escapes decode IN the scan (the hex
        // form's terminating whitespace is consumed, so a space inside the
        // name does not end the identifier).
        let mut decoded_name = String::new();
        loop {
            let Some(ch) = self.peek_char() else { break };
            if ch.is_whitespace() || ch == ':' || ch == ';' || ch == '{' || ch == '}' {
                break;
            }
            if ch == '\\' {
                self.cursor += 1;
                let Some(next) = self.peek_char() else { break };
                if next.is_ascii_hexdigit() {
                    let mut hex = String::new();
                    while let Some(h) = self.peek_char() {
                        if h.is_ascii_hexdigit() && hex.len() < 6 {
                            hex.push(h);
                            self.cursor += h.len_utf8();
                        } else {
                            break;
                        }
                    }
                    if let Some(w) = self.peek_char() {
                        if w.is_whitespace() {
                            self.cursor += w.len_utf8();
                        }
                    }
                    if let Some(cp) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                        decoded_name.push(cp);
                    }
                } else {
                    decoded_name.push(next);
                    self.cursor += next.len_utf8();
                }
                continue;
            }
            decoded_name.push(ch);
            self.cursor += ch.len_utf8();
        }
        let raw_name = decoded_name.trim().to_owned();
        let name_is_empty = raw_name.is_empty();
        let _ = name_is_empty;
        if raw_name.is_empty() {
            return None;
        }
        // css-syntax-3 section 2.1: the identifier escapes — a hex escape
        // (\6decimal[ whitespace]) decodes to the code point; a bare
        // backslash escapes the next character literally.
        let mut decoded = String::with_capacity(raw_name.len());
        let mut chars = raw_name.chars().peekable();
        while let Some(ch) = chars.next() {
            if ch == '\\' {
                match chars.peek() {
                    Some(next) if next.is_ascii_hexdigit() => {
                        let mut hex = String::new();
                        while let Some(h) = chars.peek() {
                            if h.is_ascii_hexdigit() && hex.len() < 6 {
                                hex.push(*h);
                                chars.next();
                            } else {
                                break;
                            }
                        }
                        // One whitespace after the hex terminates it.
                        if let Some(w) = chars.peek() {
                            if w.is_whitespace() {
                                chars.next();
                            }
                        }
                        if let Some(cp) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                            decoded.push(cp);
                        }
                    }
                    Some(next) => {
                        decoded.push(*next);
                        chars.next();
                    }
                    None => {}
                }
                continue;
            }
            decoded.push(ch);
        }
        let mut name = decoded.to_ascii_lowercase();
        // Vendor prefixes normalize to the unprefixed property: the iceman
        // pages use -webkit-backdrop-filter for the same effect.
        for prefix in ["-webkit-", "-moz-", "-ms-", "-o-"] {
            if let Some(stripped) = name.strip_prefix(prefix) {
                name = stripped.to_owned();
                break;
            }
        }
        Some(name)
    }

    fn consume_value(&mut self) -> String {
        let start = self.cursor;
        let mut depth_parens = 0usize;
        let mut quote: Option<char> = None;

        while let Some(ch) = self.peek_char() {
            if quote.is_some() {
                self.cursor += ch.len_utf8();
                if ch == '\\' {
                    if let Some(next) = self.peek_char() {
                        self.cursor += next.len_utf8();
                    }
                    continue;
                }
                if Some(ch) == quote {
                    quote = None;
                }
                continue;
            }

            match ch {
                '"' | '\'' => {
                    quote = Some(ch);
                    self.cursor += ch.len_utf8();
                }
                '\\' => {
                    // css-syntax-3 section 4.3.11: a backslash escape
                    // consumes the next char — \; and \} are value
                    // content, not delimiters (the ACID2 parser test's
                    // `error: \};` must not end the block early).
                    self.cursor += ch.len_utf8();
                    if let Some(next) = self.peek_char() {
                        self.cursor += next.len_utf8();
                    }
                }
                '(' => {
                    depth_parens = depth_parens.saturating_add(1);
                    self.cursor += 1;
                }
                ')' => {
                    depth_parens = depth_parens.saturating_sub(1);
                    self.cursor += 1;
                }
                ';' | '}' if depth_parens == 0 => break,
                '/' if self.input[self.cursor..].starts_with("/*") => self.skip_comment(),
                _ => self.cursor += ch.len_utf8(),
            }
        }

        // css-syntax-3 section 4: comments are whitespace tokens — the
        // captured slice spans the skipped comments, so strip them (with a
        // single space per comment to keep the value's token separation).
        let raw = &self.input[start..self.cursor];
        let mut stripped = String::with_capacity(raw.len());
        let mut rest = raw;
        while let Some(idx) = rest.find("/*") {
            stripped.push_str(rest[..idx].trim_end());
            let after = &rest[idx + 2..];
            match after.find("*/") {
                Some(end) => {
                    stripped.push(' ');
                    rest = &after[end + 2..];
                }
                None => {
                    rest = "";
                    break;
                }
            }
        }
        stripped.push_str(rest.trim_start());
        let stripped = stripped.trim().to_owned();
        // css-syntax-3 section 2.1: the value-side escapes decode the same
        // way (the declarations layer normalizes; quoted strings keep their
        // backslashes — a quote-scan guard skips their contents).
        if stripped.contains('\\') {
            let mut decoded = String::with_capacity(stripped.len());
            let mut chars = stripped.chars().peekable();
            let mut quote: Option<char> = None;
            while let Some(ch) = chars.next() {
                if let Some(q) = quote {
                    decoded.push(ch);
                    if ch == q {
                        quote = None;
                    }
                    continue;
                }
                match ch {
                    '"' | '\'' => {
                        quote = Some(ch);
                        decoded.push(ch);
                    }
                    '\\' => {
                        let Some(next) = chars.peek().copied() else {
                            decoded.push('\\');
                            break;
                        };
                        if next.is_ascii_hexdigit() {
                            let mut hex = String::new();
                            while let Some(h) = chars.peek().copied() {
                                if h.is_ascii_hexdigit() && hex.len() < 6 {
                                    hex.push(h);
                                    chars.next();
                                } else {
                                    break;
                                }
                            }
                            if let Some(w) = chars.peek().copied() {
                                if w.is_whitespace() {
                                    chars.next();
                                }
                            }
                            if let Some(cp) = u32::from_str_radix(&hex, 16).ok().and_then(char::from_u32) {
                                decoded.push(cp);
                            }
                        } else {
                            decoded.push(next);
                            chars.next();
                        }
                    }
                    _ => decoded.push(ch),
                }
            }
            return decoded.trim().to_owned();
        }
        stripped
    }

    fn consume_until(&mut self, delimiter: char) {
        while let Some(ch) = self.peek_char() {
            self.cursor += ch.len_utf8();
            if ch == delimiter {
                return;
            }
        }
    }

    fn peek_char(&self) -> Option<char> {
        self.input[self.cursor..].chars().next()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_condition_section6_semantics() {
        // Declaration test (css-conditional-3 section 6.1).
        assert_eq!(eval_supports_condition("(display: flex)"), Some(true));
        assert_eq!(eval_supports_condition("( display : flex )"), Some(true));
        assert_eq!(eval_supports_condition("((display: flex))"), Some(true));
        assert_eq!(eval_supports_condition("(unknown-prop: 1)"), Some(false));
        // "Declaration value can be empty" — grammatical, but unsupported.
        assert_eq!(eval_supports_condition("(color:)"), Some(false));
        // Negation: space and parentheses required.
        assert_eq!(eval_supports_condition("not (display: flex)"), Some(false));
        assert_eq!(eval_supports_condition("NOT (unknown-prop: 1)"), Some(true));
        assert_eq!(eval_supports_condition("not\n(display: flex)"), Some(false));
        assert_eq!(eval_supports_condition("not(display: flex)"), None);
        assert_eq!(eval_supports_condition("not display: flex"), None);
        // Conjunction / disjunction.
        assert_eq!(
            eval_supports_condition("(display: flex) and (color: red)"),
            Some(true)
        );
        assert_eq!(
            eval_supports_condition("(display: flex) and (unknown-prop: 1)"),
            Some(false)
        );
        assert_eq!(
            eval_supports_condition("(unknown-prop: 1) or (display: flex)"),
            Some(true)
        );
        assert_eq!(
            eval_supports_condition("(unknown-prop: 1) or (unknown-two: 1)"),
            Some(false)
        );
        // Whitespace before the keyword is optional after a paren.
        assert_eq!(
            eval_supports_condition("(display: flex)and (color: red)"),
            Some(true)
        );
        // A keyword glued to `(` is a function token: invalid.
        assert_eq!(
            eval_supports_condition("(display: flex) and(color: red)"),
            None
        );
        assert_eq!(eval_supports_condition("(display: flex)or(color: red)"), None);
        // Mixing and/or at one level requires parentheses.
        assert_eq!(
            eval_supports_condition("(a: b) or (c: d) and (e: f)"),
            None
        );
        // Grammatical validity of the declaration test.
        assert_eq!(eval_supports_condition("(color: red; )"), None);
        assert_eq!(eval_supports_condition("(color: red !)"), None);
        assert_eq!(eval_supports_condition("(display: flex !important)"), Some(true));
        // general-enclosed is false; unbalanced parens are invalid.
        assert_eq!(eval_supports_condition("(foo bar)"), Some(false));
        assert_eq!(eval_supports_condition("(display: flex"), None);
        // A bare declaration must be parenthesized.
        assert_eq!(eval_supports_condition("display: flex"), None);
        assert_eq!(eval_supports_condition(""), None);
        // Keyword case-insensitivity.
        assert_eq!(
            eval_supports_condition("(unknown-prop: 1) OR (display: flex)"),
            Some(true)
        );
    }

    #[test]
    fn parses_rules_and_declarations() {
        let sheet = Stylesheet::parse(
            "body { color: #000000; font-size: 10pt; }\n\
             a:link { text-decoration: none; }",
        );
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(sheet.rules[0].selectors.len(), 1);
        assert_eq!(sheet.rules[0].declarations.len(), 2);
    }

    #[test]
    fn parses_media_queries() {
        let sheet = Stylesheet::parse(
            "@media only screen { body { color: #ffffff; } }\n\
             body { color: #000000; }",
        );
        assert_eq!(sheet.rules.len(), 2);
        assert_eq!(sheet.rules[0].media.as_deref(), Some("only screen"));
        assert_eq!(sheet.rules[0].declarations[0].value, "#ffffff");
        assert_eq!(sheet.rules[1].media, None);
        assert_eq!(sheet.rules[1].declarations[0].value, "#000000");
    }

    #[test]
    fn ignores_at_rules_with_slashes_in_blocks() {
        let sheet = Stylesheet::parse(
            "@font-face { src: url('/static/font.woff2') format('woff2'); }\n\
             body { color: #000000; }",
        );
        assert_eq!(sheet.rules.len(), 1);
        assert_eq!(sheet.rules[0].selectors[0].parts[0].tag.as_deref(), Some("body"));
    }

    #[test]
    fn parses_descendant_and_class_selectors() {
        let sheet = Stylesheet::parse(".title a:link { color: #000000; }");
        let selector = &sheet.rules[0].selectors[0];
        assert_eq!(selector.parts.len(), 2);
        assert_eq!(selector.parts[0].classes, vec!["title".to_owned()]);
        assert_eq!(selector.parts[1].tag.as_deref(), Some("a"));
        assert_eq!(selector.parts[1].pseudo_classes, vec![PseudoClass::Link]);
    }

    #[test]
    fn parses_attribute_selectors() {
        let sheet = Stylesheet::parse("input[type='submit'] { font-family: monospace; }");
        let selector = &sheet.rules[0].selectors[0];
        assert_eq!(selector.parts.len(), 1);
        assert_eq!(selector.parts[0].tag.as_deref(), Some("input"));
        assert_eq!(selector.parts[0].attributes.len(), 1);
        assert_eq!(selector.parts[0].attributes[0].name, "type");
        assert_eq!(selector.parts[0].attributes[0].value.as_deref(), Some("submit"));
    }

    #[test]
    fn parses_inline_declarations() {
        let decls = parse_inline_declarations("padding:2px; width: 10px");
        assert_eq!(decls.len(), 2);
        assert_eq!(decls[0].name, "padding");
        assert_eq!(decls[0].value, "2px");
    }

    #[test]
    fn marks_unsupported_pseudo_selectors_as_unsupported() {
        // css-selectors-4 section 8 (F-194): :target/:focus/:scope parse as
        // supported pseudo-classes (their matches stay false); a genuinely
        // unknown pseudo stays unsupported. :disabled and friends ARE
        // supported (HTML 4.16.3, decided from content attributes).
        let sheet = Stylesheet::parse(".cg:bogus-pseudo { color: #000000; }");
        assert_eq!(sheet.rules.len(), 1);
        let selector = &sheet.rules[0].selectors[0];
        assert_eq!(selector.parts.len(), 1);
        assert!(selector.parts[0].unsupported);

        let sheet2 = Stylesheet::parse(".cg:target { color: #000000; }");
        assert_eq!(sheet2.rules.len(), 1);
        assert!(!sheet2.rules[0].selectors[0].parts[0].unsupported);
    }

    #[test]
    fn parses_html_dynamic_pseudo_classes() {
        let sheet = Stylesheet::parse(
            "input:disabled, input:enabled, input:checked, input:default, \
             input:required, input:optional, input:read-only, input:read-write, \
             input:valid, input:invalid, :open, :indeterminate, \
             :placeholder-shown, :modal { color: #000000; }",
        );
        assert_eq!(sheet.rules.len(), 1, "one rule, many selectors");
        let rule = &sheet.rules[0];
        assert_eq!(rule.selectors.len(), 14, "all fourteen selectors parsed");
        for selector in &rule.selectors {
            let part = &selector.parts[0];
            assert!(!part.unsupported, "{:?}", part.pseudo_classes);
            assert_eq!(part.pseudo_classes.len(), 1);
        }
    }

    #[test]
    fn parses_functional_pseudo_classes() {
        let sheet = Stylesheet::parse(
            "h1:heading, h3:heading(3), p:dir(ltr), div:dir(rtl) { color: #000000; }",
        );
        assert_eq!(sheet.rules.len(), 1);
        let rule = &sheet.rules[0];
        assert_eq!(rule.selectors.len(), 4, "all four selectors parsed");
        for selector in &rule.selectors {
            assert!(
                !selector.parts[0].unsupported,
                "{:?}",
                selector.parts[0].pseudo_classes
            );
        }
        assert_eq!(
            rule.selectors[0].parts[0].pseudo_classes,
            vec![PseudoClass::Heading(None)]
        );
        assert_eq!(
            rule.selectors[1].parts[0].pseudo_classes,
            vec![PseudoClass::Heading(Some(3))]
        );
        assert_eq!(
            rule.selectors[2].parts[0].pseudo_classes,
            vec![PseudoClass::Dir(DirValue::Ltr)]
        );
        assert_eq!(
            rule.selectors[3].parts[0].pseudo_classes,
            vec![PseudoClass::Dir(DirValue::Rtl)]
        );
    }

    #[test]
    fn rejects_unknown_functional_pseudo_classes() {
        let sheet = Stylesheet::parse("div:unknown(3) { color: #000000; }");
        assert_eq!(sheet.rules.len(), 1);
        assert!(
            sheet.rules[0].selectors[0].parts[0].unsupported,
            "an unknown functional form stays unsupported"
        );
    }

    #[test]
    fn marks_pseudo_elements_as_supported() {
        let sheet = Stylesheet::parse(".x::before { color: #000000; }");
        assert_eq!(sheet.rules.len(), 1);
        let selector = &sheet.rules[0].selectors[0];
        assert!(!selector.parts[0].unsupported);
        assert_eq!(selector.parts[0].pseudo_element, Some(PseudoElement::Before));
    }

    #[test]
    fn parses_root_pseudo_class() {
        let sheet = Stylesheet::parse(":root { color: #000000; }");
        assert_eq!(sheet.rules.len(), 1);
        let selector = &sheet.rules[0].selectors[0];
        assert_eq!(selector.parts.len(), 1);
        assert_eq!(selector.parts[0].pseudo_classes, vec![PseudoClass::Root]);
    }
}

#[cfg(test)]
mod keyframes_parse_tests {
    use super::*;

    #[test]
    fn parses_keyframes_block() {
        let sheet = Stylesheet::parse(
            "@keyframes roadMove { from { transform: translate(0, -50%); } to { transform: translate(-120px, -50%); } }",
        );
        assert_eq!(sheet.keyframes.len(), 1, "one keyframes rule");
        let kf = &sheet.keyframes[0];
        assert_eq!(kf.name, "roadmove");
        assert_eq!(kf.stops.len(), 2, "from + to");
        assert_eq!(kf.stops[0].0, 0.0);
        assert_eq!(kf.stops[1].0, 100.0);
    }

    #[test]
    fn parses_keyframes_with_percent_stops() {
        let sheet = Stylesheet::parse(
            "@keyframes sunPulse { 0%, 100% { transform: scale(1); } 50% { transform: scale(1.05); } }",
        );
        assert_eq!(sheet.keyframes.len(), 1);
        let kf = &sheet.keyframes[0];
        assert_eq!(kf.stops.len(), 3, "0%,100%,50%");
    }
}
