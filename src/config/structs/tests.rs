use super::Config;

#[test]
fn blank_fast_model_falls_back_to_main_model() {
    let mut cfg = Config {
        fast_model: "  ".into(),
        ..Config::default()
    };
    assert_eq!(cfg.fast_model_name(), cfg.model);
    cfg.fast_model = " small ".into();
    assert_eq!(cfg.fast_model_name(), "small");
}
