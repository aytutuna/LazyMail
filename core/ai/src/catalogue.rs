//! The models offered for one-click download. Only Apache-2.0 and MIT models are listed. Each
//! file is fixed by the repository's commit and its sha256 (the Git LFS object id Hugging Face
//! shows for it), so a changed or swapped file is refused.
//!
//! Licences and file ids were read from huggingface.co/api/models/<repo> (the license: tag)
//! and .../tree/<revision> on LICENCES_CHECKED. The Qwen tiers are all one family, so one
//! chat format and one way of turning thinking off cover them.

use crate::memory::Tier;

pub const LICENCES_CHECKED: &str = "2026-11-28";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileRole {
    Weights,
    /// The image half of a vision model.
    Projector,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModelFile {
    pub name: &'static str,
    pub role: FileRole,
    pub bytes: u64,
    pub sha256: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CatalogueModel {
    pub id: &'static str,
    pub tier: Tier,
    pub title: &'static str,
    pub licence: &'static str,
    pub repo: &'static str,
    /// A commit, never a branch name.
    pub revision: &'static str,
    pub files: &'static [ModelFile],
}

const fn weights(name: &'static str, bytes: u64, sha256: &'static str) -> ModelFile {
    ModelFile {
        name,
        role: FileRole::Weights,
        bytes,
        sha256,
    }
}

pub static CATALOGUE: &[CatalogueModel] = &[
    CatalogueModel {
        id: "qwen3-4b",
        tier: Tier::Small,
        title: "Qwen3 4B",
        licence: "Apache-2.0",
        repo: "Qwen/Qwen3-4B-GGUF",
        revision: "bc640142c66e1fdd12af0bd68f40445458f3869b",
        files: &[weights(
            "Qwen3-4B-Q4_K_M.gguf",
            2_497_280_256,
            "7485fe6f11af29433bc51cab58009521f205840f5b4ae3a32fa7f92e8534fdf5",
        )],
    },
    CatalogueModel {
        id: "qwen3-14b",
        tier: Tier::Medium,
        title: "Qwen3 14B",
        licence: "Apache-2.0",
        repo: "Qwen/Qwen3-14B-GGUF",
        revision: "530227a7d994db8eca5ab5ced2fb692b614357fd",
        files: &[weights(
            "Qwen3-14B-Q4_K_M.gguf",
            9_001_752_960,
            "500a8806e85ee9c83f3ae08420295592451379b4f8cf2d0f41c15dffeb6b81f0",
        )],
    },
    CatalogueModel {
        id: "qwen3-30b-a3b",
        tier: Tier::Large,
        title: "Qwen3 30B A3B",
        licence: "Apache-2.0",
        repo: "Qwen/Qwen3-30B-A3B-GGUF",
        revision: "e4d4bafdfb96a411a163846265362aceb0b9c63a",
        files: &[weights(
            "Qwen3-30B-A3B-Q4_K_M.gguf",
            18_556_685_824,
            "0d003f6662faee786ed5da3e31b29c978de5ae5d275c8794c606a7f3c01aa8f5",
        )],
    },
    CatalogueModel {
        id: "qwen3-1.7b",
        tier: Tier::Phone,
        title: "Qwen3 1.7B",
        licence: "Apache-2.0",
        repo: "Qwen/Qwen3-1.7B-GGUF",
        revision: "90862c4b9d2787eaed51d12237eafdfe7c5f6077",
        files: &[weights(
            "Qwen3-1.7B-Q8_0.gguf",
            1_834_426_016,
            "061b54daade076b5d3362dac252678d17da8c68f07560be70818cace6590cb1a",
        )],
    },
    CatalogueModel {
        id: "qwen3-embedding-0.6b",
        tier: Tier::Embedding,
        title: "Qwen3 Embedding 0.6B",
        licence: "Apache-2.0",
        repo: "Qwen/Qwen3-Embedding-0.6B-GGUF",
        revision: "370f27d7550e0def9b39c1f16d3fbaa13aa67728",
        files: &[weights(
            "Qwen3-Embedding-0.6B-Q8_0.gguf",
            639_150_592,
            "06507c7b42688469c4e7298b0a1e16deff06caf291cf0a5b278c308249c3e439",
        )],
    },
    CatalogueModel {
        id: "qwen3-vl-4b",
        tier: Tier::Vision,
        title: "Qwen3 VL 4B",
        licence: "Apache-2.0",
        repo: "Qwen/Qwen3-VL-4B-Instruct-GGUF",
        revision: "1cd86afb9a95c410a6038ab3b40d8b578c892266",
        files: &[
            weights(
                "Qwen3VL-4B-Instruct-Q4_K_M.gguf",
                2_497_281_664,
                "66358cb18bb6b3b1b6675aa412c7a88ef01d228f481184d13668e5201c730a0a",
            ),
            ModelFile {
                name: "mmproj-Qwen3VL-4B-Instruct-Q8_0.gguf",
                role: FileRole::Projector,
                bytes: 453_974_304,
                sha256: "30ba2c7dd3127a4561b6cba9d13d0f711c91bdb38742e2f56d73c8cb596bd06d",
            },
        ],
    },
];

pub fn for_tier(tier: Tier) -> Option<&'static CatalogueModel> {
    CATALOGUE.iter().find(|m| m.tier == tier)
}

pub fn by_id(id: &str) -> Option<&'static CatalogueModel> {
    CATALOGUE.iter().find(|m| m.id == id)
}

impl CatalogueModel {
    pub fn weights(&self) -> &'static ModelFile {
        self.files
            .iter()
            .find(|f| f.role == FileRole::Weights)
            .expect("every model has weights")
    }

    pub fn total_bytes(&self) -> u64 {
        self.files.iter().map(|f| f.bytes).sum()
    }

    pub fn file_url(&self, file: &ModelFile) -> String {
        format!(
            "https://huggingface.co/{}/resolve/{}/{}",
            self.repo, self.revision, file.name
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tier_is_filled_once() {
        for tier in [
            Tier::Small,
            Tier::Medium,
            Tier::Large,
            Tier::Phone,
            Tier::Embedding,
            Tier::Vision,
        ] {
            assert_eq!(CATALOGUE.iter().filter(|m| m.tier == tier).count(), 1);
        }
    }

    #[test]
    fn only_apache_and_mit_are_listed() {
        for m in CATALOGUE {
            assert!(matches!(m.licence, "Apache-2.0" | "MIT"), "{}", m.id);
        }
    }

    #[test]
    fn revisions_and_checksums_are_fixed_values() {
        let hex =
            |s: &str, n| s.len() == n && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
        for m in CATALOGUE {
            assert!(hex(m.revision, 40), "{} revision", m.id);
            assert!(!m.files.is_empty());
            for f in m.files {
                assert!(hex(f.sha256, 64), "{} {}", m.id, f.name);
                assert!(f.bytes > 0 && f.name.ends_with(".gguf"));
                assert!(!f.name.contains('/') && !f.name.contains(".."));
            }
        }
    }

    #[test]
    fn ids_are_unique_and_lookups_work() {
        for m in CATALOGUE {
            assert_eq!(CATALOGUE.iter().filter(|o| o.id == m.id).count(), 1);
            assert_eq!(by_id(m.id), Some(m));
        }
        assert_eq!(for_tier(Tier::Medium).unwrap().id, "qwen3-14b");
        assert!(by_id("nope").is_none());
    }

    #[test]
    fn the_vision_model_has_a_projector() {
        let v = for_tier(Tier::Vision).unwrap();
        assert_eq!(v.files.len(), 2);
        assert!(v.files.iter().any(|f| f.role == FileRole::Projector));
        assert_eq!(v.weights().role, FileRole::Weights);
    }

    #[test]
    fn urls_name_the_commit() {
        let m = by_id("qwen3-4b").unwrap();
        assert_eq!(
            m.file_url(m.weights()),
            "https://huggingface.co/Qwen/Qwen3-4B-GGUF/resolve/bc640142c66e1fdd12af0bd68f40445458f3869b/Qwen3-4B-Q4_K_M.gguf"
        );
    }
}
