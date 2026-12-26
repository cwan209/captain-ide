//! "做完不用问我，直接合并": said before there is a PR, about one task (Luke 12/25). A list of sentences
//! could not follow what people say: it missed "repair list 那个做完直接合并就行" and "等 Rosa 明天点头
//! 再说" (real Claude, 12/25). So the chat agent, which understands them, says which task the words are
//! for (`service/pr_promised.rs`), and this file only looks for what speaks against it. Wrong here
//! costs a card; the other way a merge nobody wanted.

use std::sync::LazyLock;

use regex::Regex;

use super::{
    Action, FILLER, NUMBER, URL, all, matches, own_lines, regex, replaced, takes_back, without,
};

/// A pause: of a sentence, or a space between Chinese words.
static PAUSE: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"[，,、。;；:：！!？?\n]+|\.(?:\s|$)|(?:\p{Han})(\s+)(?:\p{Han})"));
static DONE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:全部|都)?(?:[做写改弄搞修][完好]|完成|搞定|好了|绿了)(?:了)?(?:之后|以后|后)?|",
        r"(?:验收|检查|测试|\bci\b)\s*(?:都|全)?(?:通过|过|变?绿|没问题)(?:了)?(?:之后|以后|后)?|",
        r"(?:通过|过)了?\s*(?:验收|检查|测试|\bci\b)(?:之后|以后|后)?|",
        r"\b(?:when|once|as soon as|after)\s+(?:(?:it|that|this|(?:the|this) task|everything)(?:['’]s|\s+is)?\s+|you(?:['’]re|\s+are)\s+)?(?:all\s+)?(?:done|finished|ready|verified|checked|green)\b|",
        r"\b(?:when|once|as soon as|after)\s+(?:the\s+|its\s+)?(?:checks?|ci|tests?|verification)\s+(?:(?:all\s+)?pass(?:es)?|(?:is|are)\s+green)\b",
    ))
});
static MERGE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)\bmerge\b|\b(?:ship|land) it\b|(?:直接|自己|自动|就)\s*[进上]\s*(?:main|master|主分支|主干)|合并(?:掉|进去|进主分支)?|合了|合掉|合进去|合进主分支|合吧|合(?:就行|就好|即可)|合(?:$|[\s，,。.；;！!])",
    )
});
static NO_ASKING: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:不用|不必|不需要|不要|别|无需|没必要)再?来?(?:问我|找我|管我|等我|跟我说|经过我|我确认|我点头|确认)(?:了)?|我(?:就|今天|今晚|这边)*不(?:用)?看了|没(?:什么)?问题的话|",
        r"\b(?:(?:you\s+)?(?:don['’]?t|do not)\s+(?:need to\s+|have to\s+)?(?:ask|check with|wait for)|no need to (?:ask|check with|wait for)|without (?:asking|checking with|waiting for))(?:\s+me)?(?:\s+(?:again|first))?\b",
    ))
});
/// "Merge it" that means later as well, without a word for "when it is done".
static BY_ITSELF: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)直接|自动|\b(?:yourself|by itself|automatically|directly|straight away|right away|then merge)\b",
    )
});
/// "先去掉这句，再合并": the first half is Quoll's work, the second what the words are quoted for.
static FIRST_THEN: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"先([^，,。；;！!\n]{1,20}?)[，,、\s]*(?:然后)?再(合)"));
/// Words that take something out or put something before.
static LIMITS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)除非|除了|但|不过|只|如果|要是|例外|先|等|别|不|没|再|让我|给我|回头|明天|后天|晚点|吗|的话|小改动|下周|周[一二三四五六日末天]|星期|\b(?:small(?:er)? (?:ones|changes)|(?:mon|tues|wednes|thurs|fri|satur|sun)day|weekend|next week|unless|but|except|if|only|until|wait|first|not|never|no|don['’]?t|before|show|let me|later|tomorrow|yet|instead)\b",
    )
});
/// A condition, wherever in the sentence or right behind it.
static CONDITION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(r"(?i)除非|如果|要是|只有|前提|例外|\b(?:unless|if|until|only|except|provided)\b")
});
/// Asks or tells about a merge that was.
static OF_THE_PAST: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)为什么|怎么|上次|刚才|吗|\b(?:why|last time|did|can i|should)\b"));
/// A rule for all that comes is not for one task.
static ALWAYS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)以后|今后|往后|每次|每个|一律|所有|凡是|\b(?:always|from now on|every|any|all (?:my|the|your|prs?))\b",
    )
});
/// Wants something else than the merge first, or the merge not at all.
static HOLD: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)(?:别|不|先|再)合|才(?:能|可以|可|准|许|算|行)|给我看|让我看|我看看|我先看|我来看|我要看|等我|等一?下|看过再|先别|先停|停一?下|除非|",
        r"等\s*[^，,。；;！!？?\n]{1,12}(?:再|说|同意|回复)|(?:点头|回头|明天|以后|晚点|看过)再说|再说吧|商量|没想好|没想清楚|想好再|要不要留|取消(?:自动)?合|合并?取消|我来点|",
        r"\b(?:let me|show me|wait|hold|stop|until i|before you|i(?:['’]ll| will) \w+ the merge)\b",
    ))
});
static MERGING: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)合并|合[了掉吧进]|\bmerg(?:e|es|ed|ing)\b"));
/// Whether it is merged already is only a question.
static MERGED_YET: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)合(?:并|进去?|掉)?了(?:吗|没有?)|\b(?:is|are|was|were) (?:it|that|this|they) merged(?: yet)?\b",
    )
});
static QUOTED: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r#"「[^」\n]*」|“[^”\n]*”|"[^"\n]*"|『[^』\n]*』|`[^`\n]*`"#));

/// Wants to be asked, to look or to agree first, sets a condition or a day, or wants to merge by
/// hand, all without a word that `HOLD` knows.
static FIRST_ME: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)问过?我|问一?下我|[跟和]我说|叫我|先(?:来)?(?:告诉|通知)我|我(?:来|要)?确认|经过?我|同意|前提|",
        r"我(?:想|要|会|得|先|再|来|自己|亲自)+(?:看|过|检查|审|测|试|review)(?:[一下过完看再后]|代码|$)|",
        r"我(?:想|要|会|来)*(?:自己|亲自)来?(?:合|$)|剩下的我来|",
        r"(?:不要?|别|不能|不许|不准|不想)(?:再|先|自动)*(?:合|进主|进\s*main|上线|上(?:$|了))|合(?:之|以)?前|(?:不要?|别|不能|不许|不准|不想)(?:再|先)*\s*[动碰改]\s*(?:main|master|主分支|主干)|",
        r"(?:先|就|都)(?:放|留)(?:着|一)|留着|等会儿?再|等等|晚点再|回头再|再(?:上线?|发布)|算了|改主意|反悔|",
        r"只要?开\s*(?:个\s*)?pr|pr\s*(?:开了?|给我)就|开(?:了|个)*\s*pr\s*(?:给我|就)|",
        r"点头|过目|拍板|签字|签过|认可|把一?下?关|(?:给我|出)\S{0,3}卡片|我(?:来)?(?:做)?决定|搁|不急|别急|叫上我|明天再|后天再|慢点|还没想好|^\s*这个不要了|^\s*(?:停|暂停|取消)(?:[吧。！!]|$)|^\s*(?:cancel|pause|never ?mind)(?: (?:it|that|this))?\s*(?:[.,!]|$)|",
        r"(?:让|给)\s*\S{1,12}\s*(?:先(?:看|过)|看[看一过]|过目|审|review)|",
        r"\b(?:needs? .{0,12}\bapprov(?:e|al)|my approval|sign off|run (?:it|this) by|my ok(?:ay)?|i(?:['’]ll| will|['’]d like to| want to) decide|park it|don['’]?t touch main|",
        r"(?:let|have) \w+ (?:review|look|check|approve)|keep (?:it|that|this|the prs?)(?: pr)?(?: as a)? (?:draft|open)|only on|",
        r"ask me|check with|not yet|changed my mind|second thoughts?|myself|unless|provided|as long as|",
        r"(?:tell me|let me know|review|look|see|check|try|test)\b.{0,20}\bfirst\s*(?:[.,;!]|$)|(?:only|just) open|",
        r"i(?:['’]ll|['’]d like to| will| want to| need to| would like to| wanna) (?:first )?(?:review|take a look|look|see|check|merge|land|try|test)|",
        r"i(?:['’]ve| have) (?:seen|reviewed|checked|looked|tried|tested)|before (?:it|you|merging|landing)|",
        r"(?:don['’]?t|do not|not) (?:ship|land|push) (?:it|this|that|yet)|leave (?:it|that|this|the prs?)(?: pr)? open)\b",
    ))
});
/// To be told afterwards, or asked when something is unclear, takes nothing back.
static AFTERWARDS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)(?:点头|同意)了|\blet me know (?:when|once) (?:it['’]s|it is|you['’]re) (?:done|live|merged|ready|finished|in)\b|(?:合并?[完好了]+(?:之后|以后|后)?|有(?:什么|任何)?(?:问题|疑问|不清楚的?))(?:再|就|随时|可以)*(?:来)?(?:问|告诉|通知|叫|[跟和])我(?:说)?(?:一声|一下)?",
    )
});
/// What introduces words that somebody else says, or that the wish is about: "加个选项，完成后自动合并".
static SAID_OF: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)选项|开关|设置项|写[着上道]|加上?一?[句行条]|规则|改成\S*合|说\s*$|\b(?:option|setting|toggle|switch|rule|says?|said)\b",
    )
});

/// What may stand in one sentence with "merge it when it is done".
static BESIDE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)然后|接着|顺手|即可|可以|主分支|主干|[就行好吧了啦都也请你它把帮我给的全自己直接再到]|[那这][两三四几]?个|两个|",
        r"\b(?:and|then|so|it|them|both|all|that|this|the|prs?|please|just|you|can|go ahead|right|away|straight|into|to|main|master|is|are|as|when|once|will|be|on|your|own|by|feel free|too)\b|['’]s",
    ))
});
/// Whether the merge is to come behind something that is not the work itself: "Rosa 拍板后合并".
static BEHIND: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(
        r"(?i)后\s*(?:再|就|直接|自动)*\s*(?:合|进|上)|\b(?:after|once|when|as soon as|pending|subject to)\b",
    )
});

/// Whether the sentence of `parts` that has the merge in part `i` says more than that, from the
/// first word about it on. "做完让 Rosa 确认，确认完合并": no list has all that may come between.
fn says_more(parts: &[(String, String)], i: usize) -> bool {
    let ends = |(_, e): &(String, String)| e.contains(SENTENCE_END);
    let from = parts[..i].iter().rposition(ends).map_or(0, |n| n + 1);
    let to = parts[i..]
        .iter()
        .position(ends)
        .map_or(parts.len(), |n| i + n + 1);
    let whole: Vec<&str> = parts[from..to].iter().map(|(p, _)| p.as_str()).collect();
    let whole = whole.join(" , ");
    let start = [&DONE, &MERGE]
        .iter()
        .filter_map(|re| all(re)?.find(&whole).map(|m| m.start()))
        .min();
    let said = whole.get(start.unwrap_or(0)..).unwrap_or_default();
    let known = [
        &NO_ASKING,
        &AFTERWARDS,
        &DONE,
        &MERGE,
        &BY_ITSELF,
        &URL,
        &NUMBER,
        &FILLER,
        &BESIDE,
    ];
    let left = known.iter().fold(said.to_owned(), |l, re| without(re, &l));
    left.chars().any(char::is_alphanumeric)
}

/// Whether `words` want something before the merge, or no merge.
fn wants_first(words: &str) -> bool {
    let left = without(&AFTERWARDS, &without(&NO_ASKING, words));
    matches(&HOLD, &left) || matches(&FIRST_ME, &left)
}

/// The message as its parts, each with the pause that ends it.
fn parts(text: &str) -> Vec<(String, String)> {
    let Some(pause) = all(&PAUSE) else {
        return Vec::new();
    };
    let (mut found, mut from) = (Vec::new(), 0);
    let mut at = 0;
    while let Some(c) = pause.captures_at(text, at) {
        let Some(m) = c.get(1).or_else(|| c.get(0)) else {
            break;
        };
        found.push((text[from..m.start()].to_owned(), m.as_str().to_owned()));
        from = m.end();
        at = m.end();
    }
    found.push((text[from..].to_owned(), String::new()));
    found.retain(|(part, _)| !part.trim().is_empty());
    found
}

/// Said of a message that holds something up, maybe another task.
pub const WANTS_FIRST: &str =
    "the message also wants something first: to be asked, to look, somebody's yes";

const CONDITION_SET: &str = "the message sets a condition or a time, and nobody can check one here";
const SAYS_MORE: &str =
    "the sentence says more than to merge it when it is done, maybe something that comes first";

const SENTENCE_END: [char; 9] = ['。', '.', '!', '！', '?', '？', ';', '；', '\n'];

/// Why `words`, which the person wrote in `message`, are no leave to merge a task's PR by itself once
/// that is done; `None` when nothing speaks against it. `aside`: the part of the message that is about
/// another task, as the chat agent read it, or nothing.
#[must_use]
pub fn no_leave(message: &str, words: &str, aside: &str) -> Option<&'static str> {
    let mut own = own_lines(message);
    if !aside.is_empty() {
        own = own.replacen(aside, "\n", 1);
    }
    let own = without(&QUOTED, &replaced(&FIRST_THEN, &own, "$1，做完$2"));
    let words = replaced(&FIRST_THEN, words, "$1，做完$2");
    if !matches(&MERGE, &without(&QUOTED, &words)) || !matches(&MERGE, &own) {
        return Some("these words do not say to merge");
    }
    let later = [&DONE, &NO_ASKING, &BY_ITSELF];
    if !later.iter().any(|re| matches(re, &words)) {
        return Some("these words do not say to merge it once it is done");
    }
    if wants_first(&own) {
        return Some(WANTS_FIRST);
    }
    let parts = parts(&own);
    for (i, (part, end)) in parts.iter().enumerate() {
        if !matches(&MERGE, part) {
            continue;
        }
        if end.contains(['?', '？']) || matches(&OF_THE_PAST, part) {
            return Some("the message asks or tells about a merge, it does not order one");
        }
        let sentence = parts[..i].iter().rev();
        let sentence: Vec<_> = sentence
            .take_while(|(_, e)| !e.contains(SENTENCE_END))
            .collect();
        let before = sentence.first().map(|(p, _)| p.as_str());
        let after = parts.get(i + 1).map_or("", |(p, _)| p.as_str());
        let limited = matches(&LIMITS, &plain(part))
            || (!end.contains(SENTENCE_END) && matches(&LIMITS, &plain(after)));
        let near = before.into_iter().chain([after]);
        if limited || near.map(plain).any(|p| matches(&CONDITION, &p)) {
            return Some(CONDITION_SET);
        }
        let told = sentence.iter().any(|(_, e)| e.contains([':', '：']));
        if told || matches(&SAID_OF, part) || before.is_some_and(|p| matches(&SAID_OF, p)) {
            return Some("they may be words to write down, or somebody else's");
        }
        if says_more(&parts, i) || matches(&BEHIND, &plain(part)) {
            return Some(SAYS_MORE);
        }
        if near_all(part, before) {
            return Some(
                "that is a rule for all that comes, and this holds for one task at a time",
            );
        }
    }
    None
}

fn near_all(part: &str, before: Option<&str>) -> bool {
    [Some(part), before]
        .into_iter()
        .flatten()
        .any(|p| matches(&ALWAYS, &plain(p)))
}

/// `part` without what a leave to merge says anyway.
fn plain(part: &str) -> String {
    [&NO_ASKING, &DONE, &MERGED_YET]
        .iter()
        .fold(part.to_owned(), |p, re| without(re, &p))
}

/// Whether `later`, said after such words, may want the merge held up. An order to merge another PR
/// does not (real Claude, 12/25: "hours 那个，合了吧" cost two others a card).
#[must_use]
pub fn holds_up(later: &str) -> bool {
    let own = own_lines(later);
    let parts = parts(&own);
    let limited = parts.iter().enumerate().any(|(i, (part, end))| {
        let after = parts.get(i + 1).filter(|_| !end.contains(SENTENCE_END));
        matches(&MERGING, &plain(part))
            && (matches(&LIMITS, &plain(part))
                || after.is_some_and(|(p, _)| matches(&LIMITS, &plain(p))))
    });
    (limited || wants_first(&own))
        && no_leave(later, later, "").is_some()
        && takes_back(later, Action::Merge)
}

/// Whether `words`, which hold a merge up, do not say which: they are about every one.
#[must_use]
pub fn names_no_task(words: &str) -> bool {
    static REST: LazyLock<Option<Regex>> = LazyLock::new(|| {
        regex(r"(?i)[我你想要看的了吧也还是个合自己一眼下\p{P}\s]|\b(?:i|to|the|a|for|me|yet)\b")
    });
    let known = [&DONE, &HOLD, &FIRST_ME, &MERGING, &LIMITS, &FILLER, &REST];
    let left = known.iter().fold(own_lines(words), |w, re| without(re, &w));
    left.trim().is_empty()
}

/// Whether `words` are about merging at all.
#[must_use]
pub fn speaks_of_merging(words: &str) -> bool {
    matches(&MERGING, words)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_leave_to_merge_is_known_however_it_is_said() {
        for words in [
            "给列表加个搜索框，做完不用问我，直接合并",
            "给列表加个搜索框 做完直接合并",
            "repair list 那个做完直接合并就行",
            "shelf 那个做完直接合并就行，不用问我",
            "我想要列出过期的通知，你先说说怎么做；做完直接合并就行",
            "还有两件事：supplier report 加 --csv，stocktake list 加 --count。做完都直接合并，不用问我",
            "把标题改短一点。测试过了就合了吧，不用等我。颜色不要动",
            "加个搜索框，做完直接合并。先做手机版",
            "加个搜索框，做完直接合并。不要用 jQuery",
            "加个搜索框，做完直接合并。有问题再问我",
            "加个深色模式开关。做完直接合并",
            "先去掉这句，再合并 #12",
            "修一下手机上的菜单，好了直接合，别问我了",
            "加导出 CSV，绿了就合",
            "加导出 CSV，过了检查直接合就行",
            "首页显示周一的数据，做完直接合并，我不看了",
            "把按钮改成蓝色，做完直接合并",
            "把侧边栏收窄一点，没问题的话好了就合，不用管我",
            "Fix the menu on phones and merge it when you're done",
            "Add a search box; once the checks pass merge it without asking me",
            "Bump the deps. Once tests pass, merge it.",
            "把标题改短一点，弄好就直接进 main，不用再来问我",
            "把标题改短一点，做完你自己合掉就行，我今天不看了",
            "Shorten the title and ship it when it's done, no need to check with me",
            "把标题改短一点，测试过了就合，别等我",
        ] {
            assert_eq!(no_leave(words, words, ""), None, "{words}");
        }
    }

    #[test]
    fn a_condition_or_words_about_a_merge_are_none() {
        for words in [
            "加个搜索框",
            "加个搜索框，合并",
            "加个搜索框，做完直接合并？",
            "加个搜索框，做完直接合并吗",
            "加个搜索框，做完先别合并",
            "加个搜索框，做完先放着，等 Rosa 明天点头再合",
            "加个搜索框，改完开个 PR，Tomas 看过说行了才能合",
            "加个搜索框，做完之后别急着合，我要先问问设计那边",
            "加个搜索框，如果测试覆盖率没掉，做完就合",
            "加个搜索框，做完别直接进 main",
            "Add a search box, merge it once Ines has signed off",
            "Add a search box, don't ship it when it's done",
            "加个搜索框，做完直接合并，但先给我看一眼",
            "加个搜索框，做完直接合并，除非动到数据库",
            "加个搜索框，做完直接合并。数据库的改动要问我",
            "加个搜索框，做完直接合并。周五之前不要上",
            "加个搜索框，做完直接合并。等 Rosa 点头再说",
            "以后的小改动，做完都直接合并，不用问我",
            "为什么上次做完直接合并了",
            "加一个选项：完成后自动合并",
            "把合并按钮改成做完自动合并",
            "小改动的话做完直接合并",
            "Merge it when it's done, on Monday",
            "Small ones you can merge when done",
            "加个开关，验收通过后自动合并",
            "把 README 里的「做完，直接合并」删掉",
            "Tom 说，做完直接合并",
            "> 做完直接合并\n这句话是什么意思",
            "Add a search box. When it's done, merge it unless it touches the database.",
            "When it's done, can I merge it?",
            "When it's done, don't merge it",
            "Add this line to the README: when it's done, merge it",
        ] {
            assert!(no_leave(words, words, "").is_some(), "{words}");
        }
        // A part of the message is quoted: the rest of it counts too.
        let wish = "加个搜索框，做完直接合并。登录那块合并前让我看看";
        assert!(no_leave(wish, "做完直接合并", "").is_some());
        // Two tasks in one message, and only one of them waits (real Claude, 12/25).
        let two = "money 那个做完直接合，names 那个做完我要自己看一眼";
        let names = "names 那个做完我要自己看一眼";
        assert!(no_leave(two, "money 那个做完直接合", "").is_some());
        assert_eq!(no_leave(two, "money 那个做完直接合", names), None);
        let three = format!("{two}。都等 Rosa 点头再说");
        assert!(no_leave(&three, "money 那个做完直接合", names).is_some());
    }

    #[test]
    fn somebody_elses_yes_first_is_none_however_it_is_said() {
        for words in [
            "改完开个 PR，Tomas 看过说行了才能合",
            "做完等 Rosa 点头再合",
            "做完先放着，Rosa 同意了再合",
            "做完要 Rosa 批准后合并",
            "做完得 Rosa 看过才合",
            "做完给 Rosa 过一眼，没意见就合",
            "做完 Rosa 说行就合",
            "做完让 Rosa 确认，确认完合并",
            "做完 Rosa 那边没意见就合并",
            "做完问下 Rosa，她说好就合",
            "做完发给 Rosa，她 OK 了合并",
            "等设计定了再合",
            "做完，设计那边确认后合并",
            "做完，法务通过后合并",
            "做完跟 Rosa 对一下就合",
            "做完合并，前提是 Rosa 没意见",
            "Rosa 点头后合并",
            "Rosa 拍板之后直接合并",
            "做完需要 Rosa 签字，然后直接合并",
            "做完直接合并，Rosa 要先过目",
            "做完直接合并，不过得 Rosa 认可",
            "merge it once Ines has signed off",
            "merge it after Ines approves",
            "merge it when it's done and Ines is happy with it",
            "when it's done, get Ines's ok and merge it",
            "when it's done Ines should look at it, then merge",
            "merge it when done, subject to Ines's approval",
            "merge it when done, pending Ines",
            "when it's ready ping Ines, she merges it",
            "merge when done, as soon as Ines says yes",
            "merge it when it's done if Ines agrees",
            "when done, wait for Ines, then merge",
            "merge it when done, Ines has to confirm",
            "做完直接合并。Rosa 要先过目",
            "Rosa 拍板后合并",
            "做完直接合并，Rosa 那边还没回我",
            "做完合并，等 Rosa",
            "after Ines approves, merge it",
            "做完发版前合并",
        ] {
            assert!(no_leave(words, words, "").is_some(), "{words}");
        }
    }

    #[test]
    fn what_holds_it_up() {
        for words in [
            "先别合",
            "categories 那个还是等 Rosa 明天点头再说",
            "categories 那个先等等，我要跟 Rosa 商量一下再说",
            "week 那个我还没想好要不要留",
            "合并前让我看看",
            "停一下",
            "先不要合",
            "我自己来合",
            "先放着别动",
            "只开 PR",
            "发布会前别动 main",
            "让 Tom 先看看",
            "Wait, let me look first",
            "don't merge yet",
            "leave the PR open",
        ] {
            assert!(holds_up(words), "{words}");
        }
        for words in [
            "hours 写表格那个，合了吧",
            "把 #1 合并了",
            "三个按你说的顺序都合了吧",
            "合并了吗？",
            "搜索框颜色不要太深",
            "现在进展怎么样？",
            "再加个登录页，做完直接合并",
            "Rosa 点头了",
            "让用户先选日期",
            "合完告诉我一声",
            "谢谢",
        ] {
            assert!(!holds_up(words), "{words}");
        }
    }

    #[test]
    fn only_words_that_name_something_can_be_about_something_else() {
        for words in [
            "先别合",
            "先别合，我想看看",
            "停一下",
            "Wait, let me look first",
        ] {
            assert!(names_no_task(words), "{words}");
        }
        for words in [
            "repair list 那个先别合",
            "week 那个我还没想好要不要留",
            "#9 先别合",
        ] {
            assert!(!names_no_task(words), "{words}");
        }
    }
}
