//! Model names, kept in one place because providers retire them.
//! Checked against the providers' own documentation on 2026-12-27.

/// Google's named replacement for the retired `gemini-2.0-flash`.
pub const GEMINI_DEFAULT: &str = "gemini-3.6-flash";
pub const GEMINI: [&str; 3] = [GEMINI_DEFAULT, "gemini-3.8-flash", "gemini-3.5-flash-lite"];

pub const OPENROUTER_DEFAULT: &str = "google/gemini-3.6-flash";
pub const OPENROUTER: [&str; 4] = [
    OPENROUTER_DEFAULT,
    "google/gemini-3.5-flash-lite",
    "openai/gpt-oss-120b",
    "qwen/qwen3.8-flash",
];

/// NVIDIA lists Japanese and function calling for this one.
pub const NVIDIA_DEFAULT: &str = "nvidia/nemotron-3.5-lightning-30b-a3b";
pub const NVIDIA: [&str; 3] =
    [NVIDIA_DEFAULT, "nvidia/nemotron-3.5-super-vl-120b-a12b", "z-ai/glm-5.3-flash"];

pub const GROQ_WHISPER: &str = "whisper-large-v3";
pub const GROQ: [&str; 2] = [GROQ_WHISPER, "whisper-large-v3-turbo"];

/// Whether this can be a model's name. It becomes part of a web address, so
/// nothing in it may change where a request goes.
pub fn is_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && !s.contains("..")
        && s.starts_with(|c: char| c.is_ascii_alphanumeric() || c == '~')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || "-_.:/@~+".contains(c))
}

pub const LOCAL_SIZES: [&str; 7] =
    ["tiny", "base", "small", "medium", "large-v3-turbo", "large-v3", "large-v2"];
/// Same choices as before. Both int8 kinds use the compact file.
pub const LOCAL_COMPUTE: [&str; 3] = ["int8", "int8_float16", "float16"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalModel {
    pub file: String,
    /// Of the file as published, so that nothing else is ever loaded.
    pub sha256: &'static str,
}

/// The published files with their SHA-256.
const FILES: [(&str, &str); 14] = [
    ("tiny", "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21"),
    ("tiny-q5_1", "818710568da3ca15689e31a743197b520007872ff9576237bda97bd1b469c3d7"),
    ("base", "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe"),
    ("base-q5_1", "422f1ae452ade6f30a004d7e5c6a43195e4433bc370bf23fac9cc591f01a8898"),
    ("small", "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b"),
    ("small-q5_1", "ae85e4a935d7a567bd102fe55afc16bb595bdb618e11b2fc7591bc08120411bb"),
    ("medium", "6c14d5adee5f86394037b4e4e8b59f1673b6cee10e3cf0b11bbdbee79c156208"),
    ("medium-q5_0", "19fea4b380c3a618ec4723c3eef2eb785ffba0d0538cf43f8f235e7b3b34220f"),
    ("large-v3-turbo", "1fc70f774d38eb169993ac391eea357ef47c88757ef72ee5943879b7e8e2bc69"),
    ("large-v3-turbo-q5_0", "394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2"),
    ("large-v3", "64d182b440b98d5203c4f9bd541544d84c605196c4f7b845dfa11fb23594d1e2"),
    ("large-v3-q5_0", "d75795ecff3f83b5faa89d1900604ad8c780abd5739fae406de19f23ecd98ad1"),
    ("large-v2", "9a423fe4d40c82774b6af34115b8b935f34152246eb19e80e376071d3f999487"),
    ("large-v2-q5_0", "3a214837221e4530dbc1fe8d734f302af393eb30bd0ed046042ebf4baf70f6f2"),
];

/// The state of the repository the sums were taken from.
const REVISION: &str = "5359861c739e955e79d9a303bcbc70fb988958b1";

impl LocalModel {
    pub fn new(size: &str, compute: &str) -> Self {
        let size = if LOCAL_SIZES.contains(&size) { size } else { "large-v3-turbo" };
        let quant = match (compute, size) {
            ("float16", _) => "",
            (_, "tiny" | "base" | "small") => "-q5_1",
            _ => "-q5_0",
        };
        let name = format!("{size}{quant}");
        let sha256 = FILES.iter().find(|f| f.0 == name).map_or("", |f| f.1);
        Self { file: format!("ggml-{name}.bin"), sha256 }
    }

    pub fn url(&self) -> String {
        format!("https://huggingface.co/ggerganov/whisper.cpp/resolve/{REVISION}/{}", self.file)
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

    #[test]
    fn every_model_has_its_sum() {
        for size in LOCAL_SIZES {
            for compute in LOCAL_COMPUTE {
                let m = LocalModel::new(size, compute);
                assert_eq!(m.sha256.len(), 64, "{}", m.file);
            }
        }
    }

    #[test]
    fn a_name_cannot_lead_anywhere_else() {
        for ok in GEMINI.iter().chain(&OPENROUTER).chain(&NVIDIA).chain(&GROQ) {
            assert!(is_name(ok), "{ok}");
        }
        assert!(is_name("openai/gpt-oss-120b:free"));
        for bad in ["", "../x", "a/../b", "a b", "a?key=1", "a#b", "モデル", "/a", "a\nb", "a%2e"]
        {
            assert!(!is_name(bad), "{bad}");
        }
    }
}
