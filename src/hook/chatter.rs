//! Words a prompt uses to talk to the agent, not to name a topic: replies, fillers, pronouns,
//! time words and generic verbs, in English and Vietnamese. A prompt made only of these words
//! gets no injection from `okf hook prompt`. `okf find` ranking does not use this list.
//!
//! Written from general language use, not from the evaluation prompts.

use crate::search::Tokenizer;
use std::collections::HashSet;

const CONVERSATION: &[&str] = &[
    // replies, greetings, fillers
    "ok", "okay", "oke", "okie", "k", "yes", "yeah", "yep", "yup", "nope", "please", "pls", "plz", "thanks", "thank",
    "thx", "ty", "hi", "hello", "hey", "sorry", "good", "great", "nice", "cool", "sure", "fine", "right", "well",
    "hmm", "hm", "uh", "um", "oh", "ah", "wow", "lol", "btw", "fyi", "pm", "etc", "eh", "wtf", "damn", "agree",
    // pronouns and determiners not in the search stoplist
    "us", "u", "ur", "im", "he", "she", "him", "her", "his", "their", "theirs", "mine", "yours", "ours", "itself",
    "myself", "yourself", "ourselves", "someone", "anyone", "everyone", "something", "anything", "everything",
    "nothing", "thing", "things", "stuff", "one", "ones", "both", "each", "every", "either", "neither", "other",
    "others", "another", "same", "such", "own", "some", "more", "most", "less", "least", "much", "many", "few",
    "lot", "lots", "bit", "little", "whole", "rest", "kind", "sort", "way", "ways",
    // auxiliaries and modals
    "am", "been", "being", "had", "having", "doing", "done", "would", "could", "should", "shall", "might", "must",
    "may", "need", "needs", "want", "wants", "let", "lets", "gonna", "wanna", "gotta",
    // adverbs, time and place
    "now", "then", "again", "still", "already", "yet", "ever", "never", "always", "sometimes", "often", "soon",
    "later", "today", "tonight", "tomorrow", "yesterday", "morning", "evening", "night", "time", "times", "here",
    "there", "where", "very", "really", "quite", "too", "even", "maybe", "perhaps", "probably", "actually",
    "basically", "exactly", "instead", "else", "first", "next", "last", "before", "after", "while", "until",
    "since", "because", "though", "although", "whether", "than", "like", "up", "down", "out", "off", "over",
    "back", "away", "around", "through", "via", "per", "without", "within", "between", "under", "above",
    // generic verbs of talking, thinking and acting
    "go", "goes", "going", "went", "gone", "come", "came", "get", "gets", "got", "getting", "give", "gave",
    "take", "took", "put", "keep", "kept", "make", "makes", "made", "making", "say", "said", "tell", "told",
    "ask", "asked", "think", "thought", "know", "knew", "see", "saw", "seen", "look", "looks", "looking",
    "seem", "seems", "feel", "try", "tried", "trying", "help", "wait", "continue", "proceed", "finish",
    "finished", "happen", "happened", "mean", "meant", "guess", "hope", "wish", "care", "mind", "pick", "choose",
    "decide", "start", "started", "stop", "stopped", "pause", "resume", "redo", "retry", "repeat", "explain",
    "show", "shows", "showed", "find", "found", "work", "works", "worked", "working", "use", "used", "using",
    // numbers and ordinals as words
    "two", "three", "four", "five", "ten", "second", "third", "half",
    // Vietnamese function words, pronouns and fillers
    "và", "là", "có", "không", "ko", "k", "hông", "được", "đc", "dc", "đi", "thì", "mà", "này", "nay", "đó",
    "kia", "cho", "của", "với", "các", "những", "một", "cái", "con", "đã", "sẽ", "đang", "rồi", "nữa", "lại",
    "lần", "xem", "như", "vậy", "thế", "nào", "gì", "sao", "nhé", "nhe", "nha", "ạ", "à", "ơi", "ừ", "ừm", "vâng",
    "dạ", "tôi", "mình", "bạn", "t", "m", "em", "anh", "chị", "ta", "chúng", "họ", "nó", "cũng", "vẫn", "còn",
    "hay", "hoặc", "nếu", "khi", "để", "vì", "nên", "phải", "cần", "muốn", "làm", "xong", "chưa", "đâu", "đây",
    "ra", "vào", "lên", "xuống", "thử", "giúp", "hãy", "đừng", "chỉ", "rất", "lắm", "quá", "hơn", "nhất", "đều",
    "thôi", "luôn", "ngay", "tiếp", "tục", "bây", "giờ", "sau", "trước", "hết", "tất", "cả", "nhiều", "ít", "thấy", "biết",
    "nghĩ", "nói", "bảo", "hỏi", "xin", "cảm", "ơn", "ok", "oke", "ừa", "ha", "hả", "nhỉ", "chứ", "đấy", "kìa",
    "bị", "bởi", "từ", "tới", "đến", "trong", "ngoài", "trên", "dưới", "về", "theo", "lúc", "ở", "tại",
];

/// Search tokens of `CONVERSATION`, in the form `Tokenizer::query_terms` gives.
pub struct Lexicon {
    pub conversation: HashSet<String>,
}

impl Lexicon {
    pub fn new(tok: &Tokenizer) -> Self {
        Lexicon { conversation: CONVERSATION.iter().flat_map(|w| tok.query_terms(w)).collect() }
    }
}
