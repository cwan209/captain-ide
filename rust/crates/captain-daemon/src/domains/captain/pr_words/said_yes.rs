//! "Rosa 说可以了，合吧": the person says who agreed and orders the merge. Read as a whole it "said more
//! than a plain order" and cost a card, 3 of 3 times, right after they had been told to come back
//! with that yes (real Claude, 12/25).

use std::sync::LazyLock;

use regex::Regex;

use super::{all, matches, regex};

/// Somebody's yes at the start of the words, up to the pause behind it. Nothing about what it was
/// for: "Rosa 说 #4 可以了" may be about another PR.
static YES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)^\s*(?:(?:好[了的]?|嗯|对了|ok(?:ay)?|good news)[,，\s]+)?(?:",
        r"([\p{Han}a-z][\p{Han}\w .'’-]{0,20}?)\s*(?:看过?了?[,，\s]*)?",
        r"(?:(?:回复|回我|回)?说(?:是)?\s*(?:可以|行|没问题|没意见|同意|ok)|点头|同意|批准|签字|拍板)\s*(?:了|啦|的)*|",
        r"([a-z][\w .'’-]{0,20}?)\s+(?:(?:just|has|have|already|also)\s+)*(?:",
        r"(?:says?|said)\s+(?:(?:it|that|this)(?:['’]s|\s+is|\s+looks?)\s+)?(?:all\s+)?(?:fine|ok(?:ay)?|good|yes|lgtm)|",
        r"(?:signed|signs) (?:it )?off(?: on (?:it|this))?|approved(?: (?:it|this))?|agreed|is (?:fine|ok|okay|happy) with (?:it|this))",
        r")\s*[,，.。;；!！\n]+\s*(?:(?:so|and)\b\s*)?",
    ))
});
/// What makes it no yes, or one that is still to come.
static NO_YES: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)[不没别未无等待如若要除只问让叫请会能该若]|可能|大概|估计|好像|似乎|明天|后天|下周|谁|之前|上次|那个|这个|",
        r"\b(?:not|never|nobody|no|if|once|when|until|unless|after|before|will|would|might|may|maybe|should|has to|have to|must|ask|wait|only|who|pr)\b|n['’]t",
    ))
});

/// `words` without a yes of somebody else that comes before them, when there is more than that.
pub(super) fn without_their_yes(words: &str) -> &str {
    let Some(found) = all(&YES).and_then(|r| r.captures(words)) else {
        return words;
    };
    let whole = found.get(0).map_or("", |m| m.as_str());
    let rest = words.get(whole.len()..).unwrap_or_default();
    // "没问题" is a yes with a "no" in it, so only what stands before the verb is looked at.
    let who = found.get(1).or_else(|| found.get(2));
    if rest.trim().is_empty() || who.is_none_or(|w| matches(&NO_YES, w.as_str())) {
        return words;
    }
    rest
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn somebodys_yes_before_an_order_is_left_out() {
        for (words, rest) in [
            ("Rosa 说可以了，合吧", "合吧"),
            ("Tomas 说没问题，合了吧", "合了吧"),
            ("Tomas 看过了，说行，合吧", "合吧"),
            ("设计那边点头了，#4 合了吧", "#4 合了吧"),
            ("好了，Rosa 同意了。合并吧", "合并吧"),
            ("Ines says it's fine, merge it", "merge it"),
            ("Ines signed off, merge #4", "merge #4"),
            ("Ines has approved it, so merge it", "merge it"),
        ] {
            assert_eq!(without_their_yes(words), rest, "{words}");
        }
    }

    #[test]
    fn what_is_no_yes_yet_stays() {
        for words in [
            "Rosa 说可以合",
            "Rosa 说不行，合吧",
            "Rosa 没说可以，合吧",
            "如果 Rosa 说可以，合吧",
            "等 Rosa 点头了，合吧",
            "等 Rosa 说可以了，合吧",
            "要 Rosa 同意，合并前问问",
            "Rosa 明天说可以，合吧",
            "Rosa 说 #4 可以了，合吧",
            "names 那个 Rosa 同意了，合吧",
            "names 可以了，合吧",
            "没人同意，合吧",
            "Rosa 说可以了",
            "合吧，Rosa 说可以了",
            "If Ines says it's fine, merge it",
            "Once Ines has approved it, merge it",
            "Ines hasn't approved it, merge it",
            "Nobody said yes, merge it",
            "Ines says it's fine but slow, merge it",
        ] {
            assert_eq!(without_their_yes(words), words, "{words}");
        }
    }
}
