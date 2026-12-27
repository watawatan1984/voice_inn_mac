//! Model names, kept in one place because providers retire them.
//! Checked against the providers' own documentation on 2026-12-27.

/// Google's named replacement for the retired `gemini-2.0-flash`.
pub const GEMINI_DEFAULT: &str = "gemini-3.6-flash";
pub const GROQ_WHISPER: &str = "whisper-large-v3";
/// Groq's named replacement for `llama-3.3-70b-versatile`, which it stopped
/// serving to free and developer accounts on 2026-08-16.
pub const GROQ_REFINE: &str = "openai/gpt-oss-120b";

pub const LOCAL_SIZES: [&str; 7] =
    ["tiny", "base", "small", "medium", "large-v3-turbo", "large-v3", "large-v2"];
/// Same choices as before. Both int8 kinds use the compact file.
pub const LOCAL_COMPUTE: [&str; 3] = ["int8", "int8_float16", "float16"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalModel {
    pub file: String,
}

impl LocalModel {
    pub fn new(size: &str, compute: &str) -> Self {
        let size = if LOCAL_SIZES.contains(&size) { size } else { "large-v3-turbo" };
        let quant = match (compute, size) {
            ("float16", _) => "",
            (_, "tiny" | "base" | "small") => "-q5_1",
            _ => "-q5_0",
        };
        Self { file: format!("ggml-{size}{quant}.bin") }
    }

    pub fn url(&self) -> String {
        format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/main/{}", self.file)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_the_published_file_names() {
        assert_eq!(LocalModel::new("large-v3", "int8").file, "ggml-large-v3-q5_0.bin");
        assert_eq!(LocalModel::new("large-v3", "float16").file, "ggml-large-v3.bin");
        assert_eq!(LocalModel::new("small", "int8_float16").file, "ggml-small-q5_1.bin");
        assert_eq!(LocalModel::new("../../x", "int8").file, "ggml-large-v3-turbo-q5_0.bin");
    }
}
