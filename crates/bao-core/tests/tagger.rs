use bao_core::tagger::{MARGINS, Network};
use bao_core::{Key, Session};

/// What the hint would offer, or the text itself if there is none.
fn corrected(network: &Network, typed: &str) -> String {
    let mut session = Session::new();
    session.on_key(Key::Enter);
    session.on_key(Key::Char(typed.chars().last().unwrap()));
    session.extend_back(typed, true);
    let fixes = session.review();
    let Some(draft) = session.draft() else { return typed.to_owned() };
    let text = fixes.as_ref().map_or_else(|| draft.text(), |fixes| draft.text_with(fixes));
    let answer = network.correct(&text, &MARGINS, &|| true).unwrap();
    let Some(proposal) = draft.compare(&answer).or(fixes) else { return typed.to_owned() };
    let edit = session.accept(proposal).unwrap();
    let kept = typed.chars().count() - edit.backspaces;
    typed.chars().take(kept).chain(edit.text.chars()).collect()
}

#[test]
fn corrects_spelling_grammar_and_punctuation() {
    let network = Network::built_in();
    for (typed, expected) in [
        ("yo creo que esto es un apuesta segura ", "Yo creo que esto es una apuesta segura "),
        ("esto es un apreuba para ver si funciona ", "Esto es una prueba para ver si funciona "),
        ("no se que hacer, creo que esta mas cansado que tu. ", "No sé qué hacer, creo que está más cansado que tú. "),
        ("me gusta mucho los gatos ", "Me gustan mucho los gatos "),
        ("where did you went last night ", "Where did you go last night? "),
        ("i dont know what your talking about ", "I don't know what you're talking about "),
    ] {
        assert_eq!(corrected(&network, typed), expected);
    }
}

#[test]
fn leaves_correct_and_informal_text_alone() {
    let network = Network::built_in();
    for text in [
        "Honestly, I kinda like it, but idk if it's worth the money. ",
        "Vamos a hacer el meeting con el team de Londres a las tres. ",
        "No sé qué hacer, creo que está más cansado que tú. ",
        "https://example.com/a?b=c",
        "🙂",
        "I THINK I'M GONNA TAKE MY CHANCES, TONY. ",
        "She ran the 1,500-meter race in 4:05 and won. ",
    ] {
        assert_eq!(corrected(&network, text), text);
    }
    for text in ["", " \n"] {
        assert_eq!(network.correct(text, &MARGINS, &|| true).as_deref(), Some(text));
    }
}

#[test]
fn reads_all_of_a_long_text() {
    let network = Network::built_in();
    let sentence = "Ayer estuve en casa de mis padres y comimos muy bien. ";
    let typed = format!("{}Esto es un apuesta segura. {}", sentence.repeat(12), sentence.repeat(12));
    assert_eq!(corrected(&network, &typed), typed.replace("un apuesta", "una apuesta"));
}

#[test]
fn stops_when_nobody_waits_any_more() {
    assert_eq!(Network::built_in().correct("esto es un apuesta", &MARGINS, &|| false), None);
}
