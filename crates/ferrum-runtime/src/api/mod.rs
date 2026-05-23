pub trait RuntimeApi {
    fn version(&self) -> String;
}

pub struct FerrumRuntimeApi;

impl RuntimeApi for FerrumRuntimeApi {
    fn version(&self) -> String {
        "0.1.0".to_string()
    }
}
