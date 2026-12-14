use super::*;
use serde_json::json;

fn notification(value: Value) -> crate::CreateNotification {
    serde_json::from_value(json!({
        "origin":{"application":"test","plugin":"copilot","instance":"test"},
        "kind":"question","title":"Input","message":"","requires_response":true,
        "response":{"value_type":"json","allow_custom":true,"choices":[]},
        "bubble":value
    }))
    .unwrap()
}

fn form() -> crate::CreateNotification {
    notification(json!({"type":"questionnaire","parameters":{"questions":[
        {"id":"name","title":"Name","response":{"value_type":"text","allow_custom":true}},
        {"id":"count","title":"Count","response":{"value_type":"number","allow_custom":true,"minimum":1,"maximum":5}},
        {"id":"pick","title":"Pick","response":{"value_type":"single_choice","allow_custom":false,
            "choices":[{"id":"one","label":"One","value":1}]}},
        {"id":"optional","title":"Optional","required":false,"response":{"value_type":"json","allow_custom":true}}
    ]}}))
}

fn answer(value: Value) -> crate::Answer {
    crate::Answer {
        source: "test".into(),
        selected_choice_ids: vec![],
        value,
        note: None,
    }
}

#[test]
fn catalog_examples_are_valid_and_round_trip() {
    let examples: Value =
        serde_json::from_str(include_str!("../../../tests/fixtures/bubbles.json")).unwrap();
    let mut types = std::collections::HashSet::new();
    for example in examples.as_array().unwrap() {
        let item: crate::CreateNotification =
            serde_json::from_value(example["notification"].clone()).unwrap();
        item.validate()
            .unwrap_or_else(|error| panic!("{}: {error}", example["id"]));
        types.insert(
            example["notification"]["bubble"]["type"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
        let wire = serde_json::to_value(&item).unwrap();
        let decoded: crate::CreateNotification = serde_json::from_value(wire).unwrap();
        assert_eq!(item.bubble, decoded.bubble);
        assert_eq!(item.avatar, decoded.avatar);
    }
    assert_eq!(types.len(), 8);
}

#[test]
fn path_resources_require_known_structured_access_modes() {
    for mode in ["read", "write", "shell"] {
        let body = json!({"type":"resources","parameters":{"resources":[
            {"kind":"path","name":"/tmp/example.log","access":"","access_mode":mode}
        ]}});
        let item = notification(body.clone());
        item.validate().unwrap();
        assert_eq!(serde_json::to_value(item.bubble).unwrap(), body);
    }
    let missing = notification(json!({"type":"resources","parameters":{"resources":[
        {"kind":"path","name":"/tmp/example.log","access":"shell"}
    ]}}));
    assert!(missing.validate().is_err());
    let wrong_kind = notification(json!({"type":"resources","parameters":{"resources":[
        {"kind":"network","name":"https://example.com","access":"","access_mode":"shell"}
    ]}}));
    assert!(wrong_kind.validate().is_err());
    assert!(
        serde_json::from_value::<BubbleResource>(json!({
            "kind":"path","name":"/tmp/example.log","access":"","access_mode":"unknown"
        }))
        .is_err()
    );
}

#[test]
fn form_validates_required_types_bounds_and_unknown_keys() {
    let item = form();
    item.validate().unwrap();
    assert!(
        item.validate_answer(&answer(
            json!({"name":"Sloppy","count":3,"pick":1,"optional":null})
        ))
        .is_ok()
    );
    for value in [
        json!({}),
        json!({"name":" ","count":3,"pick":1}),
        json!({"name":true,"count":3,"pick":1}),
        json!({"name":"Sloppy","count":0,"pick":1}),
        json!({"name":"Sloppy","count":6,"pick":1}),
        json!({"name":"Sloppy","count":3,"pick":2}),
        json!({"name":"Sloppy","count":3,"pick":1,"extra":true}),
    ] {
        assert!(
            item.validate_answer(&answer(value.clone())).is_err(),
            "{value}"
        );
    }
}

#[test]
fn form_requires_json_response_and_unique_questions() {
    let mut item = form();
    item.response.as_mut().unwrap().value_type = ResponseValueType::Text;
    assert!(item.validate().is_err());
    let mut item = form();
    let Some(BubbleContent::Questionnaire { questions }) = &mut item.bubble else {
        panic!()
    };
    questions.push(questions[0].clone());
    assert!(item.validate().is_err());
}

#[test]
fn multi_choice_uses_values_not_ids_and_rejects_duplicates() {
    let spec: ResponseSpec =
        serde_json::from_value(json!({"value_type":"multi_choice","allow_custom":false,
        "choices":[{"id":"a","label":"A","value":{"key":"a"}},{"id":"b","label":"B","value":2}]}))
        .unwrap();
    assert!(spec.validate_value(&json!([{"key":"a"},2])).is_ok());
    for value in [json!(["a"]), json!([2, 2]), json!(2)] {
        assert!(spec.validate_value(&value).is_err());
    }
}

#[test]
fn cancellation_is_a_declared_top_level_choice() {
    let mut item = form();
    item.response
        .as_mut()
        .unwrap()
        .choices
        .push(crate::ResponseChoice {
            id: "cancel".into(),
            label: "Cancel".into(),
            description: None,
            value: json!({"action":"cancel"}),
        });
    let mut reply = answer(json!({"action":"cancel"}));
    assert!(item.validate_answer(&reply).is_err());
    reply.selected_choice_ids.push("cancel".into());
    assert!(item.validate_answer(&reply).is_ok());
    reply.selected_choice_ids[0] = "unknown".into();
    assert!(item.validate_answer(&reply).is_err());
}

#[test]
fn avatar_and_progress_are_bounded_and_known() {
    for state in ["thinking", "happy", "blink"] {
        assert!(
            AvatarOverride {
                state: Some(state.into()),
                red_eye_intensity: Some(0.8)
            }
            .validate()
            .is_ok()
        );
    }
    assert!(
        AvatarOverride {
            state: Some("not-an-animation".into()),
            red_eye_intensity: None
        }
        .validate()
        .is_err()
    );
    for value in [-0.1, 1.1, f64::INFINITY, f64::NAN] {
        assert!(
            AvatarOverride {
                state: None,
                red_eye_intensity: Some(value)
            }
            .validate()
            .is_err()
        );
        assert!(
            BubbleContent::Progress {
                label: "Run".into(),
                fraction: Some(value),
                steps: vec![]
            }
            .validate()
            .is_err()
        );
    }
    assert!(
        serde_json::from_value::<BubbleContent>(
            json!({"type":"html","parameters":{"html":"<script/>"}})
        )
        .is_err()
    );
    assert!(
        serde_json::from_value::<BubbleContent>(
            json!({"type":"command","parameters":{"command":"true","executable":"evil"}})
        )
        .is_err()
    );
}
