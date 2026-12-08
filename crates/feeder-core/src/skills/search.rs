use super::Skill;

const STOP_WORDS: [&str; 50] = [
    "a", "add", "all", "an", "and", "any", "are", "as", "at", "be", "by", "can", "do", "feel", "first", "for", "from", "get", "help",
    "how", "i", "in", "into", "is", "it", "just", "like", "make", "me", "more", "my", "need", "new", "of", "on", "or", "our", "please",
    "set", "so", "some", "that", "the", "thing", "this", "to", "up", "use", "want", "with",
];
const NAME_EXACT: u32 = 10;
const NAME_STEM: u32 = 7;
const PACKAGE_EXACT: u32 = 5;
const PACKAGE_STEM: u32 = 3;
const DESCRIPTION_EXACT: u32 = 3;
const DESCRIPTION_STEM: u32 = 2;
const ALL_WORDS_BONUS: u32 = 6;
const WHOLE_NAME_BONUS: u32 = 20;
const KEEP_PERCENT_OF_BEST: u32 = 40;
const SUMMARY_CHARS: usize = 160;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Match {
    Exact,
    Stem,
}

pub fn query_words(text: &str) -> Vec<String> {
    let mut words: Vec<String> = text
        .split(|c: char| !c.is_alphanumeric())
        .filter(|word| word.len() >= 2)
        .map(str::to_lowercase)
        .filter(|word| !STOP_WORDS.contains(&word.as_str()))
        .collect();
    words.dedup();
    words
}

pub fn rank_skills<'a>(skills: impl IntoIterator<Item = &'a Skill>, query: &str) -> Vec<&'a Skill> {
    let words = query_words(query);
    if words.is_empty() {
        return Vec::new();
    }
    let joined = words.join("-");
    let mut scored: Vec<(u32, &Skill)> = skills
        .into_iter()
        .filter_map(|skill| {
            let score = score(skill, &words)?;
            let whole = if skill.name.eq_ignore_ascii_case(&joined) { WHOLE_NAME_BONUS } else { 0 };
            Some((score + whole, skill))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
    let best = scored.first().map_or(0, |(score, _)| *score);
    scored.into_iter().take_while(|(score, _)| score * 100 >= best * KEEP_PERCENT_OF_BEST).map(|(_, skill)| skill).collect()
}

fn score(skill: &Skill, words: &[String]) -> Option<u32> {
    let name = query_words(&skill.name);
    let package = query_words(skill.source_repo.as_deref().unwrap_or_default());
    let description = query_words(&skill.description);
    let mut total = 0;
    let mut matched = 0;
    let mut named = false;
    for word in words {
        let title_match = best_match(word, &name);
        let package_match = best_match(word, &package);
        let description_match = best_match(word, &description);
        let identity =
            title_match.map_or(0, |m| pick(m, NAME_EXACT, NAME_STEM)) + package_match.map_or(0, |m| pick(m, PACKAGE_EXACT, PACKAGE_STEM));
        let points = identity + description_match.map_or(0, |m| pick(m, DESCRIPTION_EXACT, DESCRIPTION_STEM));
        if points > 0 {
            matched += 1;
            total += points;
            named |= identity > 0;
        }
    }
    if matched == 0 || (!named && matched * 2 < words.len()) {
        return None;
    }
    Some(total + if matched == words.len() { ALL_WORDS_BONUS } else { 0 })
}

fn pick(found: Match, exact: u32, stem: u32) -> u32 {
    if found == Match::Exact { exact } else { stem }
}

fn best_match(word: &str, tokens: &[String]) -> Option<Match> {
    let mut best = None;
    for token in tokens {
        if token == word {
            return Some(Match::Exact);
        }
        if shares_stem(word, token) {
            best = Some(Match::Stem);
        }
    }
    best
}

fn shares_stem(a: &str, b: &str) -> bool {
    let shortest = a.len().min(b.len());
    if shortest < 4 {
        return false;
    }
    let common = a.bytes().zip(b.bytes()).take_while(|(x, y)| x == y).count();
    common >= 4.max(shortest.saturating_sub(1))
}

pub fn summary(description: &str) -> String {
    let flat = description.split_whitespace().collect::<Vec<_>>().join(" ");
    let sentence = flat.find(". ").map_or(flat.as_str(), |end| &flat[..=end]);
    if sentence.chars().count() <= SUMMARY_CHARS {
        return sentence.to_string();
    }
    let cut: String = sentence.chars().take(SUMMARY_CHARS - 1).collect();
    format!("{}…", cut.trim_end())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;

    fn skill(name: &str, description: &str, repo: Option<&str>) -> Skill {
        Skill {
            id: 1,
            name: name.into(),
            description: description.into(),
            source: Some(PathBuf::from("/tmp/x")),
            source_repo: repo.map(str::to_string),
            source_hash: None,
            content_hash: String::new(),
            files: 1,
            bytes: 1,
            created_at: 0,
            updated_at: 0,
            synced_at: None,
            shared_override: None,
            on_request: false,
        }
    }

    fn names<'a>(ranked: &[&'a Skill]) -> Vec<&'a str> {
        ranked.iter().map(|skill| skill.name.as_str()).collect()
    }

    #[test]
    fn names_beat_descriptions_and_stems_match_related_words() {
        let skills = vec![
            skill("animate", "Build an animation from scratch.", Some("emilkowalski/skills")),
            skill("review-animations", "Critique existing motion.", Some("emilkowalski/skills")),
            skill("pdf", "Read PDF files. Mentions animation once.", None),
            skill("rust-review", "Review Rust code.", None),
        ];
        let ranked = rank_skills(&skills, "animation");
        assert_eq!(names(&ranked)[..2], ["animate", "review-animations"]);
        assert_eq!(names(&rank_skills(&skills, "review my rust code")), ["rust-review"]);
        assert!(rank_skills(&skills, "the and of").is_empty());
    }

    #[test]
    fn filler_words_and_thin_description_matches_return_nothing() {
        let skills = vec![
            skill("make-bot-ui", "Build a bot UI.", None),
            skill("animate", "Build an animation from scratch. Pick a spring curve.", None),
            skill("morning", "Plan the day. Set up a cluster of tasks.", None),
        ];
        assert_eq!(names(&rank_skills(&skills, "make the drawer feel springy")), ["animate"]);
        assert!(rank_skills(&skills, "set up kubernetes cluster nodes").is_empty());
        let unrelated = [skill("remove-animations", "Remove decorative motion from an interface.", Some("emil/skills"))];
        assert!(rank_skills(&unrelated, "Remotion captions").is_empty());
    }

    #[test]
    fn partial_matches_still_rank_and_package_words_count() {
        let skills = vec![
            skill("gestures", "Drag and swipe interactions.", Some("emilkowalski/skills")),
            skill("tdd", "Red green refactor.", Some("mattpocock/skills")),
        ];
        assert_eq!(names(&rank_skills(&skills, "emilkowalski swipe polish")), ["gestures"]);
        assert_eq!(names(&rank_skills(&skills, "tdd")), ["tdd"]);
    }

    #[test]
    fn a_query_that_spells_the_name_wins() {
        let skills = vec![skill("rust-review", "Review Rust.", None), skill("rust-best-practices", "Write Rust. Review Rust.", None)];
        assert_eq!(names(&rank_skills(&skills, "rust review"))[0], "rust-review");
    }

    #[test]
    fn summaries_keep_the_first_sentence_and_stay_short() {
        assert_eq!(summary("Build things.  Then more."), "Build things.");
        assert_eq!(summary("No full stop"), "No full stop");
        let long = "word ".repeat(80);
        let cut = summary(&long);
        assert_eq!(cut.chars().count(), SUMMARY_CHARS);
        assert!(cut.ends_with('…'));
    }
}
