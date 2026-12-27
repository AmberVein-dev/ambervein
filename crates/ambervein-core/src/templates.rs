use crate::aliases::is_chinese_locale;
use crate::models::{BusinessStage, ProjectTemplate, StageStatus};
use std::collections::HashMap;

pub fn available_templates_for_locale(locale: Option<&str>) -> Vec<ProjectTemplate> {
    if is_chinese_locale(locale) {
        return vec![
            ProjectTemplate {
                id: "game_develop".to_string(),
                name: "独立游戏开发 (Game Dev)".to_string(),
                description: "面向独立游戏与互动作品：立项策划、玩法原型、美术音频、核心实现、测试发布与归档。".to_string(),
                default_fields: vec![
                    ("项目类型".to_string(), "独立游戏 / 互动作品".to_string()),
                    ("核心负责人".to_string(), "制作人".to_string()),
                    ("当前里程碑".to_string(), "Playtest 原型".to_string()),
                    ("目标平台".to_string(), "PC / Web".to_string()),
                    ("项目状态".to_string(), "立项中".to_string()),
                ],
            },
            ProjectTemplate {
                id: "software_dev".to_string(),
                name: "软件工程研发 (Software Dev)".to_string(),
                description: "需求规格、架构设计、核心研发、测试验收与发布运维。".to_string(),
                default_fields: vec![
                    ("技术栈".to_string(), "Rust / TypeScript".to_string()),
                    ("负责人".to_string(), "Tech Lead".to_string()),
                    ("目标版本".to_string(), "v1.0".to_string()),
                ],
            },
            ProjectTemplate {
                id: "creative_media".to_string(),
                name: "创意素材与视听制作 (Creative Media)".to_string(),
                description: "面向视频、美术与音频创作者：创意脚本、素材生成筛选、剪辑合成、审片定稿与发布。".to_string(),
                default_fields: vec![
                    ("作品形态".to_string(), "视频 / 视听 / 多模态内容".to_string()),
                    ("导演/主创".to_string(), "主创".to_string()),
                    ("输出规格".to_string(), "1080p / 4K".to_string()),
                    ("发布渠道".to_string(), "待定".to_string()),
                ],
            },
            ProjectTemplate {
                id: "general_project".to_string(),
                name: "通用项目与资料管理 (General)".to_string(),
                description: "启动规划、资料收集、执行推进、评审交付与归档复盘。".to_string(),
                default_fields: vec![
                    ("负责人".to_string(), "项目经理".to_string()),
                    ("来源/归属".to_string(), "内部项目".to_string()),
                    ("优先级".to_string(), "P1".to_string()),
                ],
            },
        ];
    }

    vec![
        ProjectTemplate {
            id: "game_develop".to_string(),
            name: "Indie Game Development".to_string(),
            description: "Built for indie games & interactive media: concept pitch, gameplay prototype, art/audio assets, core implementation, playtest & archive.".to_string(),
            default_fields: vec![
                ("Project Type".to_string(), "Indie Game / Interactive".to_string()),
                ("Lead".to_string(), "Producer".to_string()),
                ("Milestone".to_string(), "Playtest Prototype".to_string()),
                ("Target Platform".to_string(), "PC / Web".to_string()),
                ("Status".to_string(), "Pre-production".to_string()),
            ],
        },
        ProjectTemplate {
            id: "software_dev".to_string(),
            name: "Software Engineering".to_string(),
            description: "Requirements, architecture design, core implementation, verification & release.".to_string(),
            default_fields: vec![
                ("Stack".to_string(), "Rust / TypeScript".to_string()),
                ("Owner".to_string(), "Tech Lead".to_string()),
                ("Target Release".to_string(), "v1.0".to_string()),
            ],
        },
        ProjectTemplate {
            id: "creative_media".to_string(),
            name: "Creative Media & Audio-Visual".to_string(),
            description: "For video, art & audio creators: script & storyboard, asset generation & triage, editing, review & final export.".to_string(),
            default_fields: vec![
                ("Format".to_string(), "Video / Audio / Multimodal".to_string()),
                ("Director".to_string(), "Creator".to_string()),
                ("Output Spec".to_string(), "1080p / 4K".to_string()),
                ("Channel".to_string(), "TBD".to_string()),
            ],
        },
        ProjectTemplate {
            id: "general_project".to_string(),
            name: "General Project & Knowledge Base".to_string(),
            description: "Planning, asset collection, execution, review delivery & retrospective archive.".to_string(),
            default_fields: vec![
                ("Owner".to_string(), "Project Lead".to_string()),
                ("Scope".to_string(), "Internal".to_string()),
                ("Priority".to_string(), "P1".to_string()),
            ],
        },
    ]
}

pub fn available_templates() -> Vec<ProjectTemplate> {
    available_templates_for_locale(Some("en"))
}

pub fn default_custom_fields_for_locale(template_id: &str, locale: Option<&str>) -> HashMap<String, String> {
    available_templates_for_locale(locale)
        .into_iter()
        .find(|t| t.id == template_id)
        .map(|t| t.default_fields.into_iter().collect())
        .unwrap_or_default()
}

pub fn default_custom_fields(template_id: &str) -> HashMap<String, String> {
    default_custom_fields_for_locale(template_id, Some("en"))
}

pub fn build_default_stages_for_locale(template_id: &str, locale: Option<&str>) -> Vec<BusinessStage> {
    let zh = is_chinese_locale(locale);
    match template_id {
        "game_develop" => vec![
            BusinessStage {
                id: "stage-concept".to_string(),
                name: if zh { "01 立项与世界观策划" } else { "01 Concept & Worldbuilding" }.to_string(),
                order: 1,
                status: StageStatus::InProgress,
                owner: if zh { "主策" } else { "Lead Designer" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#6366f1".to_string(),
                deliverables: vec!["ROADMAP.md".to_string(), "CONCEPT_BRIEF.md".to_string()],
            },
            BusinessStage {
                id: "stage-design".to_string(),
                name: if zh { "02 系统与玩法设计" } else { "02 Systems & Gameplay Design" }.to_string(),
                order: 2,
                status: StageStatus::NotStarted,
                owner: if zh { "系统策划" } else { "System Designer" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#0ea5e9".to_string(),
                deliverables: vec!["GAME_DESIGN.md".to_string()],
            },
            BusinessStage {
                id: "stage-code".to_string(),
                name: if zh { "03 核心程序与美术资源" } else { "03 Core Code & Art Assets" }.to_string(),
                order: 3,
                status: StageStatus::NotStarted,
                owner: if zh { "主程" } else { "Lead Engineer" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#10b981".to_string(),
                deliverables: vec!["src/".to_string(), "assets/".to_string()],
            },
            BusinessStage {
                id: "stage-release".to_string(),
                name: if zh { "04 构建、测试与发布" } else { "04 Build, Playtest & Release" }.to_string(),
                order: 4,
                status: StageStatus::NotStarted,
                owner: if zh { "QA / 发布" } else { "QA / Release" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#f59e0b".to_string(),
                deliverables: vec!["build/".to_string(), "Release Notes".to_string()],
            },
            BusinessStage {
                id: "stage-archive".to_string(),
                name: if zh { "05 版本归档与复盘" } else { "05 Archive & Postmortem" }.to_string(),
                order: 5,
                status: StageStatus::NotStarted,
                owner: if zh { "制作人" } else { "Producer" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#64748b".to_string(),
                deliverables: vec!["archive/".to_string()],
            },
        ],
        "software_dev" => vec![
            BusinessStage {
                id: "stage-req".to_string(),
                name: if zh { "01 需求与产品规格" } else { "01 Requirements & Product Spec" }.to_string(),
                order: 1,
                status: StageStatus::InProgress,
                owner: "PM".to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#6366f1".to_string(),
                deliverables: vec!["PRD.md".to_string()],
            },
            BusinessStage {
                id: "stage-arch".to_string(),
                name: if zh { "02 架构与技术设计" } else { "02 Architecture & Technical Design" }.to_string(),
                order: 2,
                status: StageStatus::NotStarted,
                owner: "Architect".to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#0ea5e9".to_string(),
                deliverables: vec!["ARCHITECTURE.md".to_string()],
            },
            BusinessStage {
                id: "stage-impl".to_string(),
                name: if zh { "03 核心开发实现" } else { "03 Core Implementation" }.to_string(),
                order: 3,
                status: StageStatus::NotStarted,
                owner: "Dev".to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#10b981".to_string(),
                deliverables: vec!["src/".to_string()],
            },
            BusinessStage {
                id: "stage-qa".to_string(),
                name: if zh { "04 测试与发布上线" } else { "04 QA & Release" }.to_string(),
                order: 4,
                status: StageStatus::NotStarted,
                owner: "QA".to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#f59e0b".to_string(),
                deliverables: vec!["Release Notes".to_string()],
            },
        ],
        "creative_media" => vec![
            BusinessStage {
                id: "stage-script".to_string(),
                name: if zh { "01 创意脚本与分镜" } else { "01 Script & Storyboard" }.to_string(),
                order: 1,
                status: StageStatus::InProgress,
                owner: if zh { "编导" } else { "Director" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#6366f1".to_string(),
                deliverables: vec![if zh { "脚本 / 分镜表" } else { "Script / Storyboard" }.to_string()],
            },
            BusinessStage {
                id: "stage-assets".to_string(),
                name: if zh { "02 视觉与音频素材生成" } else { "02 Visual & Audio Asset Generation" }.to_string(),
                order: 2,
                status: StageStatus::NotStarted,
                owner: if zh { "美术 / 音频" } else { "Art / Audio" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#0ea5e9".to_string(),
                deliverables: vec![if zh { "筛选后的候选素材" } else { "Curated Candidate Assets" }.to_string()],
            },
            BusinessStage {
                id: "stage-edit".to_string(),
                name: if zh { "03 剪辑合成与精修" } else { "03 Editing & Compositing" }.to_string(),
                order: 3,
                status: StageStatus::NotStarted,
                owner: if zh { "后期" } else { "Post-production" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#10b981".to_string(),
                deliverables: vec![if zh { "粗剪 / 精剪工程" } else { "Rough / Fine Cut" }.to_string()],
            },
            BusinessStage {
                id: "stage-publish".to_string(),
                name: if zh { "04 审片定稿与发布" } else { "04 Final Review & Publish" }.to_string(),
                order: 4,
                status: StageStatus::NotStarted,
                owner: if zh { "主创" } else { "Creator" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#f59e0b".to_string(),
                deliverables: vec![if zh { "成片定稿 / 封面" } else { "Final Master / Cover" }.to_string()],
            },
        ],
        _ => vec![
            BusinessStage {
                id: "stage-init".to_string(),
                name: if zh { "01 启动与规划" } else { "01 Kickoff & Planning" }.to_string(),
                order: 1,
                status: StageStatus::InProgress,
                owner: if zh { "负责人" } else { "Owner" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#6366f1".to_string(),
                deliverables: vec![if zh { "项目计划" } else { "Project Plan" }.to_string()],
            },
            BusinessStage {
                id: "stage-exec".to_string(),
                name: if zh { "02 执行与产出" } else { "02 Execution & Delivery" }.to_string(),
                order: 2,
                status: StageStatus::NotStarted,
                owner: if zh { "执行人" } else { "Contributor" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#10b981".to_string(),
                deliverables: vec![if zh { "核心交付物" } else { "Core Deliverables" }.to_string()],
            },
            BusinessStage {
                id: "stage-close".to_string(),
                name: if zh { "03 验收与归档" } else { "03 Review & Archive" }.to_string(),
                order: 3,
                status: StageStatus::NotStarted,
                owner: if zh { "负责人" } else { "Owner" }.to_string(),
                start_date: None,
                due_date: None,
                progress: 0,
                color: "#f59e0b".to_string(),
                deliverables: vec![if zh { "验收报告" } else { "Sign-off Report" }.to_string()],
            },
        ],
    }
}

pub fn build_default_stages(template_id: &str) -> Vec<BusinessStage> {
    build_default_stages_for_locale(template_id, Some("en"))
}

/// Heuristic mapping from relative path to default stage based on project template.
pub fn infer_stage_for_path(template_id: &str, relative_path: &str) -> Option<String> {
    let lower = relative_path.to_lowercase();
    match template_id {
        "game_develop" => {
            if lower.starts_with("archive") {
                Some("stage-archive".to_string())
            } else if lower.contains("roadmap")
                || lower.contains("concept")
                || lower.contains("brief")
            {
                Some("stage-concept".to_string())
            } else if lower.contains("design") || lower.contains("handoff") {
                Some("stage-design".to_string())
            } else if lower.contains("deploy") || lower.contains("/build") || lower.ends_with("build") {
                Some("stage-release".to_string())
            } else if lower.contains("/src")
                || lower.ends_with("src")
                || lower.contains("/scripts")
                || lower.ends_with("scripts")
                || lower.contains("assets")
            {
                Some("stage-code".to_string())
            } else {
                None
            }
        }
        "software_dev" => {
            if lower.contains("prd") || lower.contains("spec") || lower.ends_with("readme.md") {
                Some("stage-req".to_string())
            } else if lower.contains("arch") || lower.contains("design") || lower.contains("rfc") {
                Some("stage-arch".to_string())
            } else if lower.contains("test") || lower.contains("release") || lower.contains("deploy") {
                Some("stage-qa".to_string())
            } else if lower.contains("src") || lower.contains("crates") || lower.contains("web") {
                Some("stage-impl".to_string())
            } else {
                None
            }
        }
        "creative_media" => {
            if lower.contains("script") || lower.contains("storyboard") || lower.contains("lyric") {
                Some("stage-script".to_string())
            } else if lower.contains("audio")
                || lower.contains("music")
                || lower.contains("image")
                || lower.contains("asset")
                || lower.contains("prompt")
            {
                Some("stage-assets".to_string())
            } else if lower.contains("edit") || lower.contains("timeline") || lower.contains("draft") {
                Some("stage-edit".to_string())
            } else if lower.contains("export") || lower.contains("final") || lower.contains("release") {
                Some("stage-publish".to_string())
            } else {
                None
            }
        }
        _ => None,
    }
}
