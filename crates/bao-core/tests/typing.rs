//! Types into a pretend text field and checks what ends up in it.

use bao_core::{Edit, Key, Session};

struct Field {
    session: Session,
    text: String,
}

impl Field {
    fn new() -> Self {
        let mut session = Session::new();
        session.on_key(Key::Enter);
        Self { session, text: String::new() }
    }

    fn apply(&mut self, edit: &Edit) {
        for _ in 0..edit.backspaces {
            self.text.pop().expect("an edit never deletes more than was typed");
        }
        self.text.push_str(&edit.text);
    }

    fn press(&mut self, key: Key) {
        let edit = self.session.on_key(key);
        if let Some(edit) = &edit {
            self.apply(edit);
        }
        if edit.is_none_or(|e| e.resend_key) {
            match key {
                Key::Char(c) => self.text.push(c),
                Key::Enter => self.text.push('\n'),
                Key::Backspace => {
                    self.text.pop();
                }
                Key::CaretMoved => {}
            }
        }
    }

    fn type_text(&mut self, text: &str) -> &mut Self {
        text.chars().for_each(|c| self.press(if c == '\n' { Key::Enter } else { Key::Char(c) }));
        self
    }

    fn pause(&mut self) -> &mut Self {
        if let Some(proposal) = self.session.review() {
            assert!(self.text.ends_with(&proposal.expected_before_caret));
            let edit = self.session.accept(proposal).expect("nothing was typed since");
            self.apply(&edit);
        }
        self
    }
}

fn words(text: &str) -> String {
    Field::new().type_text(text).text.clone()
}

fn paused(text: &str) -> String {
    Field::new().type_text(text).pause().text.clone()
}

#[test]
fn fixes_each_word_as_it_is_finished() {
    assert_eq!(
        words("teh wrod is here becuase i recieve thier note "),
        "the word is here because I receive their note "
    );
    assert_eq!(words("i dont know\n"), "I don't know\n");
}

#[test]
fn moves_a_space_that_came_early_or_late() {
    for (typed, expected) in [
        (
            "por ejemplo yo ahora estoy escribiend opero me he equivocado ",
            "por ejemplo yo ahora estoy escribiendo pero me he equivocado ",
        ),
        ("estoy escribiendop ero me ", "estoy escribiendo pero me "),
        ("voy a l acasa ", "voy a la casa "),
        ("i am goin gto the shop ", "I am going to the shop "),
    ] {
        assert_eq!(words(typed), expected);
    }
    // Both words exist, so this one needs the whole sentence.
    assert_eq!(paused("this is tot he point "), "this is to the point ");
}

#[test]
fn moves_a_space_beside_a_typo() {
    assert_eq!(
        paused("vale esto es un apreuba para ver si realmente esta vaina funciona"),
        "vale esto es una prueba para ver si realmente esta vaina funciona"
    );
    assert_eq!(paused("estoy hacinedol a comida "), "estoy haciendo la comida ");
    assert_eq!(paused("this is a tset fo rmy freind "), "this is a test for my friend ");
}

#[test]
fn backspace_takes_a_moved_space_back() {
    let mut field = Field::new();
    field.type_text("estoy escribiend opero ");
    assert_eq!(field.text, "estoy escribiendo pero ");
    field.press(Key::Backspace);
    // The first word had been completed before the second one showed that the space was early.
    assert_eq!(field.text, "estoy escribiendo opero ");
}

#[test]
fn a_proposal_shows_the_corrected_sentence() {
    let mut field = Field::new();
    field.type_text("All good. i got a letter form my friend");
    let proposal = field.session.review().expect("there is something to fix");
    let shown: Vec<_> = proposal.preview.iter().map(|piece| (piece.text.as_str(), piece.is_fixed)).collect();
    assert_eq!(shown, [(" I got a letter ", false), ("from", true), (" my friend", false)]);
    assert_eq!(field.text, "All good. I got a letter form my friend");
}

#[test]
fn adds_clear_spanish_accents_at_once() {
    assert_eq!(words("manana tambien voy a la estacion "), "mañana también voy a la estación ");
}

#[test]
fn a_pause_uses_the_sentence_to_choose_accents() {
    assert_eq!(
        paused("no se que hacer, creo que esta mas cansado que tu."),
        "no sé qué hacer, creo que está más cansado que tú."
    );
    assert_eq!(paused("esta casa es para el nino"), "esta casa es para el niño");
    assert_eq!(paused("se fue a su casa"), "se fue a su casa");
}

#[test]
fn a_pause_fixes_real_words_that_do_not_fit() {
    assert_eq!(paused("i got a letter form my friend"), "I got a letter from my friend");
    assert_eq!(paused("please fill in the form"), "please fill in the form");
}

#[test]
fn a_pause_untangles_a_jumbled_sentence() {
    assert_eq!(
        paused("wuold yuo liek ot go otu wiht me tomorow nigth"),
        "would you like to go out with me tomorrow night"
    );
    assert_eq!(paused("the cat is ont he roof"), "the cat is on the roof");
    assert_eq!(paused("muy bien, graciaspor preguntar"), "muy bien, gracias por preguntar");
}

#[test]
fn the_language_can_change_between_sentences() {
    let (spanish, english) =
        ("no se que hacer, creo que esta mas cansado que tu. ", "wuold yuo liek ot go otu wiht me tomorow nigth. ");
    let (fixed_spanish, fixed_english) =
        ("no sé qué hacer, creo que está más cansado que tú. ", "would you like to go out with me tomorrow night. ");
    assert_eq!(paused(&format!("{spanish}{english}")), format!("{fixed_spanish}{fixed_english}"));
    assert_eq!(paused(&format!("{english}{spanish}")), format!("{fixed_english}{fixed_spanish}"));
}

#[test]
fn never_rewords_correct_text() {
    for text in [
        "The results was not what we expected, but them is fine.",
        "Him and me goes to the shop yesterday.",
        "vamos a hacer el meeting con el team de Londres",
        "the london office uses kubernetes and postgres on the vm",
        "He despises the thresholds you picked.",
        "Solo quiero este libro, no ese.",
        "jajaja sooo good lol",
    ] {
        assert_eq!(paused(text), text);
    }
}

#[test]
fn leaves_links_code_names_and_capitals_alone() {
    for text in [
        "see www.exmaple.com and teh@exmaple.com ok ",
        "run {teh} mian.py now ",
        "ask Jhon Smtih about it ",
        "NASA adn TEH stuff ",
    ] {
        let expected = text.replace(" adn ", " and ");
        assert_eq!(paused(text), expected);
    }
}

#[test]
fn a_pause_never_edits_across_something_the_app_may_have_changed() {
    let text = "i got a letter form my friend @anna ";
    assert_eq!(paused(text), words(text));
}

#[test]
fn a_time_or_file_name_does_not_shield_what_comes_before_it() {
    assert_eq!(
        paused("i got a letter form my friend at 5pm in notes.txt ok"),
        "I got a letter from my friend at 5pm in notes.txt ok"
    );
}

#[test]
fn text_from_before_a_click_is_fixed_too() {
    let mut field = Field::new();
    field.press(Key::CaretMoved);
    field.type_text("my friend ");
    field.text = "Hello.\ni got a letter form my friend ".into();
    field.session.extend_back(&field.text, true);
    field.pause();
    assert_eq!(field.text, "Hello.\nI got a letter from my friend ");
}

#[test]
fn text_that_does_not_match_what_was_typed_is_not_used() {
    let mut field = Field::new();
    field.type_text("my friend ");
    field.session.extend_back("i got a letter form your friend ", true);
    assert_eq!(field.session.draft().unwrap().text(), "my friend ");
}

#[test]
fn only_a_word_that_starts_a_sentence_gets_a_capital() {
    let compared = |typed: &str, before_caret: &str, is_all: bool, answer: &str| {
        let mut field = Field::new();
        field.press(Key::CaretMoved);
        field.type_text(typed);
        field.session.extend_back(before_caret, is_all);
        field.text = before_caret.into();
        if let Some(proposal) = field.session.draft().and_then(|draft| draft.compare(answer)) {
            let edit = field.session.accept(proposal).unwrap();
            field.apply(&edit);
        }
        field.text
    };
    assert_eq!(compared("yo creo ", "yo creo ", true, "Yo creo"), "Yo creo ");
    assert_eq!(compared("yo creo ", "yo creo ", false, "Creo"), "yo creo ");
    let link = "mira www.exmaple.com esta bien ";
    assert_eq!(compared("bien ", link, true, "Está bien"), "mira www.exmaple.com está bien ");
}

#[test]
fn a_proofread_text_can_be_accepted_and_taken_back() {
    let mut field = Field::new();
    field.type_text("Bien. creo que es un apuesta segura ");
    let proposal = field.session.draft().unwrap().compare("Bien. Creo que es una apuesta segura.").unwrap();
    let shown: Vec<_> = proposal.preview.iter().map(|piece| (piece.text.as_str(), piece.is_fixed)).collect();
    assert_eq!(shown, [(" ", false), ("Creo", true), (" que es ", false), ("una", true), (" apuesta segura ", false)]);
    let edit = field.session.accept(proposal).unwrap();
    field.apply(&edit);
    assert_eq!(field.text, "Bien. Creo que es una apuesta segura ");
    field.press(Key::Backspace);
    assert_eq!(field.text, "Bien. creo que es un apuesta segura ");
    assert_eq!(field.session.draft().unwrap().compare("Bien. Creo que es una apuesta segura."), None);
}

#[test]
fn a_word_still_being_typed_is_not_completed() {
    assert_eq!(paused("I will recei"), "I will recei");
    assert_eq!(paused("tengo mucho trabjo"), "tengo mucho trabajo");
}

#[test]
fn backspace_takes_a_fix_back_for_good() {
    let mut field = Field::new();
    field.type_text("open teh ");
    field.press(Key::Backspace);
    assert_eq!(field.text, "open teh ");
    assert_eq!(field.session.take_undone().as_deref(), Some("teh"));
    field.type_text("and teh ").pause();
    assert_eq!(field.text, "open teh and teh ");
}

#[test]
fn backspace_takes_a_pause_fix_back() {
    let mut field = Field::new();
    field.type_text("i got a letter form my friend").pause();
    field.press(Key::Backspace);
    assert_eq!(field.text, "I got a letter form my friend");
    field.press(Key::Backspace);
    assert_eq!(field.text, "I got a letter form my frien");
}

#[test]
fn a_key_after_the_proposal_makes_it_stale() {
    let mut field = Field::new();
    field.type_text("i got a letter form my friend");
    let proposal = field.session.review().expect("there is something to fix");
    field.type_text("s");
    assert_eq!(field.session.accept(proposal), None);
}

#[test]
fn the_tail_of_an_unseen_word_is_left_alone() {
    let mut field = Field::new();
    field.press(Key::CaretMoved);
    field.type_text("ection ").pause();
    assert_eq!(field.text, "ection ");
}

#[test]
fn the_first_words_after_a_click_are_fixed_at_once() {
    for (typed, expected) in [
        ("teh wrod is ", "the word is "),
        ("becuase of ", "because of "),
        ("manana voy ", "mañana voy "),
        ("tambien voy ", "también voy "),
    ] {
        let mut field = Field::new();
        field.press(Key::CaretMoved);
        assert_eq!(field.type_text(typed).text, expected);
    }
}

#[test]
fn ignored_words_stay() {
    let mut field = Field::new();
    field.session.ignore("Teh");
    field.type_text("open teh door ");
    field.session.stop_ignoring("teh");
    field.type_text("and teh window ");
    assert_eq!(field.text, "open teh door and the window ");
}

#[test]
fn long_text_keeps_working() {
    let mut field = Field::new();
    for _ in 0..60 {
        field.type_text("teh wrod is here becuase we recieve thier note. ").pause();
    }
    assert_eq!(field.text, "the word is here because we receive their note. ".repeat(60));
}
