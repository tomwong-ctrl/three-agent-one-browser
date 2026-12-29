use crate::css::{PseudoClass, PseudoElement, Rule, Selector, Specificity};
use crate::dom::Element;

pub(super) fn match_rule(rule: &Rule, element: &Element, ancestors: &[&Element]) -> Option<(Specificity, u32)> {
    let mut best: Option<Specificity> = None;
    for selector in &rule.selectors {
        if selector_matches(selector, element, ancestors) {
            let spec = selector.specificity();
            best = Some(best.map_or(spec, |b| b.max(spec)));
        }
    }
    best.map(|spec| (spec, rule.order))
}

pub(super) fn selector_matches(
    selector: &Selector,
    element: &Element,
    ancestors: &[&Element],
) -> bool {
    let result = selector_matches_inner(selector, element, ancestors);
    if std::env::var_os("OAB_SEL_DIAG").is_some() {
        let names: Vec<String> = selector
            .parts
            .iter()
            .map(|p| {
                format!(
                    "[tag={:?} id={:?} cls={:?} attrs={:?} unsup={}]",
                    p.tag, p.id, p.classes, p.attributes, p.unsupported
                )
            })
            .collect();
        let anc_names: Vec<String> = ancestors
            .iter()
            .map(|a| {
                let cls = if a.attributes.classes.is_empty() {
                    String::new()
                } else {
                    format!(".<{}>", a.attributes.classes.join("."))
                };
                format!("{}{}", a.name, cls)
            })
            .collect();
        eprintln!(
            "[seldiag] sel={} elem={} anc=[{}] -> {}",
            names.join(" "),
            element.name,
            anc_names.join(","),
            result
        );
    }
    result
}

fn selector_matches_inner(
    selector: &Selector,
    element: &Element,
    ancestors: &[&Element],
) -> bool {
    if selector.parts.is_empty() {
        return false;
    }
    if std::env::var_os("OAB_SEL_DIAG").is_some() {
        let names: Vec<String> = selector
            .parts
            .iter()
            .map(|p| {
                format!(
                    "[tag={:?} id={:?} cls={:?}]",
                    p.tag, p.id, p.classes
                )
            })
            .collect();
        eprintln!(
            "[seldiag] sel={} elem={}",
            names.join(" "),
            element.name
        );
    }

    let last = &selector.parts[selector.parts.len() - 1];
    // Synthetic pseudo-element nodes (created for ::before/::after content)
    // match only rules that carry the matching pseudo element; ordinary rules
    // never match them directly (inherited properties still flow from the
    // origin element through normal parent-child inheritance).
    if element.attributes.get("__pseudo").is_some() {
        let Some(pe) = last.pseudo_element else {
            return false;
        };
        let marker = element.attributes.get("__pseudo").unwrap_or("");
        let marker = marker.to_ascii_lowercase();
        let wanted = match pe {
            PseudoElement::Before => "before",
            PseudoElement::After => "after",
        };
        if marker != wanted {
            return false;
        }
        // The compound's other parts describe the ORIGIN element: the pseudo
        // node's parent. Ancestor parts chain above it as usual.
        let Some(parent) = ancestors.last() else {
            return false;
        };
        let parent_ancestors: &[&Element] = &ancestors[..ancestors.len() - 1];
        if !compound_matches_without_pseudo(last, parent, parent_ancestors) {
            return false;
        }
        let mut ancestor_index = parent_ancestors.len();
        for part in selector.parts[..selector.parts.len() - 1].iter().rev() {
            let mut matched = false;
            while ancestor_index > 0 {
                ancestor_index -= 1;
                if compound_matches(part, parent_ancestors[ancestor_index], &parent_ancestors[..ancestor_index]) {
                    matched = true;
                    break;
                }
            }
            if !matched {
                return false;
            }
        }
        return true;
    }

    // ::before/::after rules style only their synthetic pseudo node, never the
    // origin element itself. Matching them here would overwrite the origin's
    // own box (e.g. .bird's 34px/60px/40px with the pseudo wing's 18px/0/2px).
    if last.pseudo_element.is_some() {
        return false;
    }

    if !compound_matches(last, element, ancestors) {
        return false;
    }

    // css-selectors-3 section 8: the combinator-aware walk. parts[i+1] has
    // matched `current`; parts[i] must match per combinators[i]:
    //   Descendant — an ancestor of current; Child — current's parent;
    //   Next/Subsequent — current's previous element siblings.
    // The compute path pushes the element ITSELF onto the ancestors (the
    // probe recursion); the walk needs the PROPER ancestors, so the
    // element itself is stripped before walking.
    let proper: &[&Element] = if ancestors
        .last()
        .map(|a| std::ptr::eq(*a, element))
        .unwrap_or(false)
    {
        &ancestors[..ancestors.len() - 1]
    } else {
        ancestors
    };
    let mut current: &Element = element;
    let mut current_ancestors: &[&Element] = proper;
    for (part_index, part) in selector.parts[..selector.parts.len() - 1]
        .iter()
        .enumerate()
        .rev()
    {
        let comb = selector
            .combinators
            .get(part_index)
            .copied()
            .unwrap_or(crate::css::Combinator::Descendant);
        match comb {
            crate::css::Combinator::Child => {
                let Some(parent) = current_ancestors.last() else {
                    return false;
                };
                let ok = compound_matches(
                    part,
                    parent,
                    &current_ancestors[..current_ancestors.len() - 1],
                );
                if !ok {
                    return false;
                }
                current = parent;
                current_ancestors = &current_ancestors[..current_ancestors.len() - 1];
            }
            crate::css::Combinator::NextSibling => {
                let Some(parent) = current_ancestors.last() else {
                    return false;
                };
                let mut prev: Option<&Element> = None;
                for child in &parent.children {
                    if let crate::dom::Node::Element(el) = child {
                        if std::ptr::eq(el, current) {
                            break;
                        }
                        prev = Some(el);
                    }
                }
                let Some(prev) = prev else {
                    return false;
                };
                if !compound_matches(part, prev, current_ancestors) {
                    return false;
                }
                current = prev;
            }
            crate::css::Combinator::SubsequentSibling => {
                let Some(parent) = current_ancestors.last() else {
                    return false;
                };
                let mut matched = false;
                for child in &parent.children {
                    if let crate::dom::Node::Element(el) = child {
                        if std::ptr::eq(el, current) {
                            break;
                        }
                        if compound_matches(part, el, current_ancestors) {
                            matched = true;
                            break;
                        }
                    }
                }
                if !matched {
                    return false;
                }
            }
            crate::css::Combinator::Descendant => {
                let mut matched = false;
                let mut idx = current_ancestors.len();
                while idx > 0 {
                    idx -= 1;
                    if compound_matches(
                        part,
                        current_ancestors[idx],
                        &current_ancestors[..idx],
                    ) {
                        matched = true;
                        // The matched ancestor becomes `current` — the
                        // next (earlier) part must match a PROPER ancestor
                        // of it, so the scope shrinks past this node
                        // (css-selectors-3 section 8: each combinator
                        // consumes its match).
                        current = current_ancestors[idx];
                        current_ancestors = &current_ancestors[..idx];
                        break;
                    }
                }
                if !matched {
                    return false;
                }
            }
        }
    }

    true
}


fn compound_matches_without_pseudo(
    selector: &crate::css::CompoundSelector,
    element: &Element,
    ancestors: &[&Element],
) -> bool {
    let copy = crate::css::CompoundSelector {
        tag: selector.tag.clone(),
        id: selector.id.clone(),
        classes: selector.classes.clone(),
        attributes: selector.attributes.clone(),
        pseudo_classes: selector.pseudo_classes.clone(),
        pseudo_element: None,
        unsupported: selector.unsupported,
    };
    compound_matches(&copy, element, ancestors)
}

pub(super) fn compound_matches(selector: &crate::css::CompoundSelector, element: &Element, ancestors: &[&Element]) -> bool {
    if selector.unsupported {
        return false;
    }

    // The synthetic document root is not an element: no selector matches
    // it — not even the universal one. Without this guard the acid2's
    // `* html .parser` star-hack matches (the walk sees the root as the
    // '*' ancestor) and the gray declaration wrongly wins.
    if element.name == "#document" {
        return false;
    }

    if let Some(tag) = selector.tag.as_deref() {
        // selectors-3 section 6.2: the universal selector "*" matches
        // every element type.
        if tag != "*" && element.name != tag {
            return false;
        }
    }

    if let Some(id) = selector.id.as_deref() {
        if element.attributes.id.as_deref() != Some(id) {
            return false;
        }
    }

    for class in &selector.classes {
        if !element.attributes.has_class(class) {
            return false;
        }
    }

    for attr in &selector.attributes {
        let Some(value) = element.attributes.get(&attr.name) else {
            return false;
        };
        if let Some(expected) = attr.value.as_deref() {
            // HTML 4.16.2: the listed attribute names compare ASCII
            // case-insensitively; everything else compares exactly.
            let exact = |v: &str, e: &str| {
                if attribute_value_is_case_insensitive(&attr.name) {
                    v.eq_ignore_ascii_case(e)
                } else {
                    v == e
                }
            };
            // css-selectors-3 section 6.3: the match operators.
            let matched = match attr.match_op {
                crate::css::AttrMatch::Exact => exact(value, expected),
                crate::css::AttrMatch::Word => {
                    value.split_whitespace().any(|word| exact(word, expected))
                }
                crate::css::AttrMatch::Hyphen => {
                    value == expected
                        || value
                            .strip_prefix(expected)
                            .is_some_and(|rest| rest.starts_with('-'))
                }
                crate::css::AttrMatch::Prefix => {
                    value.len() >= expected.len()
                        && exact(&value[..expected.len()], expected)
                }
                crate::css::AttrMatch::Suffix => {
                    value.len() >= expected.len()
                        && exact(&value[value.len() - expected.len()..], expected)
                }
                crate::css::AttrMatch::Substring => value.contains(expected),
            };
            if !matched {
                return false;
            }
        }
    }

    for pseudo in &selector.pseudo_classes {
        if !pseudo_matches(pseudo, element, ancestors) {
            return false;
        }
    }

    true
}

// HTML 4.16.2: attribute selectors treat the values of these attribute names
// as ASCII case-insensitive.
fn attribute_value_is_case_insensitive(name: &str) -> bool {
    matches!(
        name,
        "accept"
            | "accept-charset"
            | "align"
            | "alink"
            | "axis"
            | "bgcolor"
            | "charset"
            | "checked"
            | "clear"
            | "codetype"
            | "color"
            | "compact"
            | "declare"
            | "defer"
            | "dir"
            | "direction"
            | "disabled"
            | "enctype"
            | "face"
            | "frame"
            | "hreflang"
            | "http-equiv"
            | "lang"
            | "language"
            | "link"
            | "media"
            | "method"
            | "multiple"
            | "nohref"
            | "noresize"
            | "noshade"
            | "nowrap"
            | "readonly"
            | "rel"
            | "rev"
            | "rules"
            | "scope"
            | "scrolling"
            | "selected"
            | "shape"
            | "target"
            | "text"
            | "type"
            | "valign"
            | "valuetype"
            | "vlink"
    )
}

// The form-associated elements the :disabled/:enabled pseudo-classes apply to
// (HTML 4.15 and 4.16.3).
fn is_form_control(name: &str) -> bool {
    matches!(
        name,
        "button" | "input" | "select" | "textarea" | "optgroup" | "option" | "fieldset"
    )
}

// HTML 4.15 "actually disabled": an element is actually disabled when its own
// disabled attribute is set, when an ancestor select/fieldset is disabled, or
// when it is a form control inside a disabled fieldset.
fn is_actually_disabled(element: &Element, ancestors: &[&Element]) -> bool {
    if !is_form_control(&element.name) {
        return false;
    }
    let has = |el: &Element, attr: &str| el.attributes.get(attr).is_some();
    if has(element, "disabled") {
        return true;
    }
    // An optgroup/option under a disabled select is disabled too.
    let mut select_disabled = false;
    let mut fieldset_disabled = false;
    for ancestor in ancestors.iter().rev() {
        match ancestor.name.as_str() {
            "select" => select_disabled = has(ancestor, "disabled"),
            "fieldset" => {
                if has(ancestor, "disabled") {
                    fieldset_disabled = true;
                }
            }
            _ => {}
        }
    }
    if matches!(element.name.as_str(), "optgroup" | "option") && select_disabled {
        return true;
    }
    // A form control inside a disabled fieldset (4.10.19.5).
    if fieldset_disabled && !matches!(element.name.as_str(), "fieldset") {
        return true;
    }
    false
}

/// css-selectors-4 section 4.6: whether any descendant of the element
/// matches one of the compound selectors.
fn descendants_match(
    element: &Element,
    parts: &[crate::css::CompoundSelector],
) -> bool {
    element.children.iter().any(|child| match child {
        crate::dom::Node::Element(el) => {
            parts.iter().any(|part| {
                compound_matches_no_pseudo_root(part, el)
            }) || descendants_match(el, parts)
        }
        _ => false,
    })
}

/// The descendant's own match: the compound check without the pseudo
/// classes (the :has inner selectors evaluate structurally).
fn compound_matches_no_pseudo_root(
    part: &crate::css::CompoundSelector,
    el: &Element,
) -> bool {
    // Reuse the main matcher with an empty ancestor scope.
    compound_matches(part, el, &[])
}

fn pseudo_matches(pseudo: &PseudoClass, element: &Element, ancestors: &[&Element]) -> bool {
    match pseudo {
        PseudoClass::AnyLink => {
            // css-selectors-4 section 8.1: :any-link matches a, area and
            // link elements with an href.
            (element.name == "a" || element.name == "area" || element.name == "link")
                && element.attributes.get("href").is_some()
        }
        PseudoClass::Link => {
            (element.name == "a" || element.name == "area")
                && element.attributes.get("href").is_some()
        }
        PseudoClass::Visited => false,
        // :hover matches the pointer chain the host mirrors onto the tree as
        // a transient attribute (target + ancestors). The host recomputes the
        // chain on pointer moves and DOM snapshots.
        PseudoClass::Hover => element
            .attributes
            .get("data-oab-hover")
            .is_some_and(|value| value == "1"),
        PseudoClass::Root => element.name == "html",
        PseudoClass::NthChild(pattern) => nth_child_matches(element, ancestors, pattern.clone()),
        PseudoClass::NthLastChild(pattern) => {
            nth_last_child_matches(element, ancestors, pattern.clone())
        }
        PseudoClass::OnlyChild => only_child_matches(element, ancestors),
        PseudoClass::NthOfType(pattern) => {
            nth_of_type_matches(element, ancestors, pattern.clone(), false)
        }
        PseudoClass::NthLastOfType(pattern) => {
            nth_of_type_matches(element, ancestors, pattern.clone(), true)
        }
        PseudoClass::OnlyOfType => only_of_type_matches(element, ancestors),
        // css-selectors-4 sections 3.1/4.3: the logical combinations.
        PseudoClass::Is(parts) => parts
            .iter()
            .any(|part| compound_matches(part, element, ancestors)),
        PseudoClass::Where(parts) => parts
            .iter()
            .any(|part| compound_matches(part, element, ancestors)),
        PseudoClass::Not(parts) => !parts
            .iter()
            .any(|part| compound_matches(part, element, ancestors)),
        PseudoClass::HasDescendant(parts) => {
            // css-selectors-4 section 4.6: a descendant matching any part.
            descendants_match(element, parts)
        }
        PseudoClass::HasChild(parts) => {
            // A direct child matching any part.
            element.children.iter().any(|child| match child {
                crate::dom::Node::Element(el) => parts
                    .iter()
                    .any(|part| compound_matches(part, el, ancestors)),
                _ => false,
            })
        }

        // comment is not content; any text node, even whitespace, is).
        PseudoClass::Empty => !element.children.iter().any(|child| match child {
            crate::dom::Node::Element(_) => true,
            crate::dom::Node::Text(text) => !text.is_empty(),
        }),
        // css-selectors-4 section 8: the engine's interactivity model
        // leaves the focus/target states false.
        PseudoClass::Target => false,
        PseudoClass::Focus => false,
        // css-selectors-4 section 9: :scope matches the scoping root (the
        // html element in the engine's flat scope).
        PseudoClass::Scope => element.name == "html",
        PseudoClass::Lang(code) => {
            // The element's or the nearest ancestor's lang attribute
            // matches the code prefix.
            let lang = element.attributes.get("lang");
            let lang = match lang {
                Some(l) => Some(l.trim().to_ascii_lowercase()),
                None => ancestors
                    .iter()
                    .rev()
                    .find_map(|a| {
                        a.attributes
                            .get("lang")
                            .map(|l| l.trim().to_ascii_lowercase())
                    }),
            };
            match lang {
                Some(l) => l == *code || l.starts_with(&format!("{code}-")),
                None => false,
            }
        }
        // HTML 4.16.3: decided from content attributes only.
        PseudoClass::Disabled => is_actually_disabled(element, ancestors),
        PseudoClass::Enabled => {
            is_form_control(&element.name) && !is_actually_disabled(element, ancestors)
        }
        PseudoClass::Checked => {
            let Some(value) = element.attributes.get("type") else {
                return false;
            };
            match element.name.as_str() {
                "input" => {
                    matches!(value.to_ascii_lowercase().as_str(), "checkbox" | "radio")
                        && element.attributes.get("checked").is_some()
                }
                "option" => element.attributes.get("selected").is_some(),
                _ => false,
            }
        }
        PseudoClass::Default => match element.name.as_str() {
            "input" => {
                let Some(value) = element.attributes.get("type") else {
                    return false;
                };
                matches!(
                    value.to_ascii_lowercase().as_str(),
                    "checkbox" | "radio"
                ) && element.attributes.get("checked").is_some()
            }
            "option" => element.attributes.get("selected").is_some(),
            _ => false,
        },
        PseudoClass::Required => match element.name.as_str() {
            "input" => input_requires(element),
            "select" | "textarea" => element.attributes.get("required").is_some(),
            _ => false,
        },
        PseudoClass::Optional => match element.name.as_str() {
            "input" => input_accepts_required(element) && !input_requires(element),
            "select" | "textarea" => element.attributes.get("required").is_none(),
            _ => false,
        },
        PseudoClass::ReadOnly => {
            !is_read_write(element)
        }
        PseudoClass::ReadWrite => is_read_write(element),
        // The engine's constraint model reports every candidate as valid (no
        // constraint implementations), so :valid matches the candidates and
        // :invalid matches nothing.
        PseudoClass::Valid => is_constraint_candidate(element),
        PseudoClass::Invalid => false,
        // :heading matches h1..h6; the optional argument narrows to a level.
        PseudoClass::Heading(level) => match level {
            None => matches!(
                element.name.as_str(),
                "h1" | "h2" | "h3" | "h4" | "h5" | "h6"
            ),
            Some(want) => element.name == format!("h{want}"),
        },
        // :open covers details/dialog carrying an open attribute.
        PseudoClass::Open => {
            matches!(element.name.as_str(), "details" | "dialog")
                && element.attributes.get("open").is_some()
        }
        // :indeterminate: a progress with no value, or a radio button group
        // with nothing checked.
        PseudoClass::Indeterminate => match element.name.as_str() {
            "progress" => element.attributes.get("value").is_none(),
            "input" => {
                let Some(value) = element.attributes.get("type") else {
                    return false;
                };
                value.eq_ignore_ascii_case("radio")
                    && radio_group_unchecked(element, ancestors)
            }
            _ => false,
        },
        // :placeholder-shown: a placeholder whose value is currently empty.
        PseudoClass::PlaceholderShown => {
            element.name == "input"
                && element.attributes.get("placeholder").is_some()
                && element
                    .attributes
                    .get("value")
                    .map(|v| v.is_empty())
                    .unwrap_or(true)
        }
        // :modal: the bridge marks a modal dialog with a `modal` attribute.
        PseudoClass::Modal => {
            element.name == "dialog" && element.attributes.get("modal").is_some()
        }
        PseudoClass::Dir(want) => direction_of(element, ancestors) == *want,
    }
}

// The directionality of an element: its own dir attribute when it spells a
// direction, else the nearest ancestor's, else ltr (HTML 3.2.6).
fn direction_of(element: &Element, ancestors: &[&Element]) -> crate::css::DirValue {
    let mut rtl = false;
    if let Some(dir) = element.attributes.get("dir") {
        if dir.eq_ignore_ascii_case("rtl") || dir.eq_ignore_ascii_case("ltr") {
            rtl = dir.eq_ignore_ascii_case("rtl");
        }
    } else {
        for ancestor in ancestors.iter().rev() {
            let Some(dir) = ancestor.attributes.get("dir") else {
                continue;
            };
            rtl = dir.eq_ignore_ascii_case("rtl");
            break;
        }
    }
    if rtl {
        crate::css::DirValue::Rtl
    } else {
        crate::css::DirValue::Ltr
    }
}

// True when the element's radio button group (same name, same parent) has no
// checked radio.
fn radio_group_unchecked(element: &Element, ancestors: &[&Element]) -> bool {
    let Some(name) = element.attributes.get("name") else {
        return false;
    };
    let Some(parent) = ancestors.last() else {
        return false;
    };
    for child in &parent.children {
        let crate::dom::Node::Element(sibling) = child else {
            continue;
        };
        if sibling.attributes.get("name") != Some(name) {
            continue;
        }
        let Some(value) = sibling.attributes.get("type") else {
            continue;
        };
        if !value.eq_ignore_ascii_case("radio") {
            continue;
        }
        if sibling.attributes.get("checked").is_some() {
            return false;
        }
    }
    true
}

// HTML 4.16.3: "input elements that are required" -- the required attribute
// applies to the states that support it.
fn input_requires(element: &Element) -> bool {
    input_accepts_required(element) && element.attributes.get("required").is_some()
}

fn input_accepts_required(element: &Element) -> bool {
    if element.name != "input" {
        return false;
    }
    let Some(value) = element.attributes.get("type") else {
        // No type attribute: the Text state, which supports required.
        return true;
    };
    !matches!(
        value.to_ascii_lowercase().as_str(),
        "hidden" | "reset" | "button" | "image" | "submit"
    )
}

// HTML 4.16.3: read-write matches input/textarea that are mutable and not
// disabled; read-only matches everything else.
fn is_read_write(element: &Element) -> bool {
    if matches!(element.name.as_str(), "input" | "textarea") {
        return element.attributes.get("readonly").is_none()
            && element.attributes.get("disabled").is_none();
    }
    false
}

// HTML 4.16.3: candidates for constraint validation are the submittable
// form controls.
fn is_constraint_candidate(element: &Element) -> bool {
    match element.name.as_str() {
        "input" => {
            let Some(value) = element.attributes.get("type") else {
                return true;
            };
            !matches!(
                value.to_ascii_lowercase().as_str(),
                "hidden" | "reset" | "button" | "submit"
            )
        }
        "button" => {
            let Some(value) = element.attributes.get("type") else {
                return true;
            };
            matches!(value.to_ascii_lowercase().as_str(), "submit" | "")
        }
        "select" | "textarea" => true,
        _ => false,
    }
}

fn nth_child_matches(element: &Element, ancestors: &[&Element], pattern: crate::css::NthChildPattern) -> bool {
    let Some(parent) = ancestors.last() else {
        return false;
    };
    // css-selectors-4 section 14.1: with an `of S` filter the index counts
    // only the siblings matching the selector list; the element itself must
    // also match S.
    if let Some(filter) = &pattern.of_filter {
        if std::env::var_os("OAB_NTH_DIAG").is_some() {
            eprintln!("[nthdiag] of_filter={:?} elem={}", filter, element.name);
        }
        let matches_filter = |candidate: &Element| -> bool {
            filter.split(',').any(|part| {
                let cs = crate::css::parse_compound_selector(part.trim());
                !cs.unsupported && compound_matches(&cs, candidate, ancestors)
            })
        };
        if !matches_filter(element) {
            return false;
        }
        let mut index = 0usize;
        for child in &parent.children {
            let crate::dom::Node::Element(el) = child else {
                continue;
            };
            if matches_filter(el) {
                index = index.saturating_add(1);
                if std::ptr::eq(el, element) {
                    break;
                }
            }
        }
        return index > 0 && matches_an_plus_b(index, pattern.a, pattern.b);
    }
    let Some(index) = nth_child_index(parent, element) else {
        return false;
    };
    matches_an_plus_b(index, pattern.a, pattern.b)
}

/// css-selectors-3 section 6.6.5: the of-type index counts only the
/// same-tag element siblings.
fn nth_of_type_matches(
    element: &Element,
    ancestors: &[&Element],
    pattern: crate::css::NthChildPattern,
    from_end: bool,
) -> bool {
    let Some(parent) = ancestors.last() else {
        return false;
    };
    let tag = element.name.to_ascii_lowercase();
    let mut index = 0usize;
    let mut total = 0usize;
    let mut found: Option<usize> = None;
    for child in &parent.children {
        let crate::dom::Node::Element(el) = child else {
            continue;
        };
        if el.name.to_ascii_lowercase() != tag {
            continue;
        }
        total = total.saturating_add(1);
        index = total;
        if std::ptr::eq(el, element) {
            found = Some(index);
        }
    }
    let index = if from_end {
        found.map(|f| total.saturating_sub(f) + 1)
    } else {
        found
    };
    match index {
        Some(i) => matches_an_plus_b(i, pattern.a, pattern.b),
        None => false,
    }
}

fn only_of_type_matches(element: &Element, ancestors: &[&Element]) -> bool {
    let Some(parent) = ancestors.last() else {
        return false;
    };
    let tag = element.name.to_ascii_lowercase();
    let mut same_tag = 0usize;
    let mut is_present = false;
    for child in &parent.children {
        let crate::dom::Node::Element(el) = child else {
            continue;
        };
        if el.name.to_ascii_lowercase() != tag {
            continue;
        }
        same_tag = same_tag.saturating_add(1);
        if std::ptr::eq(el, element) {
            is_present = true;
        }
    }
    same_tag == 1 && is_present
}

fn nth_last_child_matches(
    element: &Element,
    ancestors: &[&Element],
    pattern: crate::css::NthChildPattern,
) -> bool {
    let Some(parent) = ancestors.last() else {
        return false;
    };
    // The last-position index: total element children + 1 - forward index.
    let Some(forward) = nth_child_index(parent, element) else {
        return false;
    };
    let total = parent
        .children
        .iter()
        .filter(|child| matches!(child, crate::dom::Node::Element(_)))
        .count();
    let from_end = total.saturating_sub(forward) + 1;
    matches_an_plus_b(from_end, pattern.a, pattern.b)
}

fn only_child_matches(element: &Element, ancestors: &[&Element]) -> bool {
    let Some(parent) = ancestors.last() else {
        return false;
    };
    parent
        .children
        .iter()
        .filter(|child| matches!(child, crate::dom::Node::Element(_)))
        .count()
        == 1
        && nth_child_index(parent, element).is_some()
}

fn nth_child_index(parent: &Element, element: &Element) -> Option<usize> {
    let mut index = 0usize;
    for child in &parent.children {
        let crate::dom::Node::Element(el) = child else {
            continue;
        };
        index = index.saturating_add(1);
        if std::ptr::eq(el, element) {
            return Some(index);
        }
    }
    None
}

fn matches_an_plus_b(index: usize, a: i32, b: i32) -> bool {
    if index == 0 {
        return false;
    }
    let index = index.min(i32::MAX as usize) as i32;

    if a == 0 {
        return index == b;
    }

    if a > 0 {
        if index < b {
            return false;
        }
        (index - b) % a == 0
    } else {
        if index > b {
            return false;
        }
        let step = -a;
        (b - index) % step == 0
    }
}
