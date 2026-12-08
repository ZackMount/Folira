use std::{collections::HashSet, fmt::Write as _};

pub(super) const EXT_VIDEO: &[&str] = &[
    "mp4", "mov", "mkv", "avi", "webm", "m4v", "mpeg", "mpg", "mts", "m2ts", "flv", "wmv", "vob",
    "ogv", "3gp", "3g2", "mxf", "prores", "rmvb", "rm", "f4v", "asf", "braw", "r3d", "divx",
    "xvid", "hevc", "h264", "h265", "y4m",
];
pub(super) const EXT_AUDIO: &[&str] = &[
    "mp3", "wav", "flac", "m4a", "aac", "ogg", "oga", "opus", "aiff", "aif", "aifc", "alac", "wma",
    "mka", "mid", "midi", "caf", "ac3", "dts", "dsf", "dff", "ape", "wv", "amr", "m4b", "m4r",
    "au", "snd", "pcm", "spx",
];
pub(super) const EXT_IMAGE: &[&str] = &[
    "png", "jpg", "jpeg", "heic", "heif", "webp", "gif", "avif", "jxl", "bmp", "ico", "icns",
    "tif", "tiff", "psd", "psb", "ai", "eps", "svg", "raw", "dng", "cr2", "cr3", "nef", "arw",
    "orf", "rw2", "raf", "srw", "pef", "exr", "hdr", "tga", "dds", "ktx", "ktx2", "xcf", "afphoto",
    "afdesign", "sketch", "fig", "cur", "jp2", "pbm", "pgm", "ppm",
];
pub(super) const EXT_ARCHIVE: &[&str] = &[
    "zip", "7z", "tar", "gz", "tgz", "rar", "xz", "txz", "bz2", "tbz2", "zst", "tzst", "lz4",
    "lzma", "lzh", "lha", "cab", "jar", "war", "ear", "cpio", "xar", "aar", "br", "deb", "rpm",
    "xpi", "crx", "whl", "z", "tbz", "tlz", "sit", "sitx", "ace", "zoo", "arj",
];
pub(super) const EXT_CODE: &[&str] = &[
    "rs",
    "rlib",
    "rmeta",
    "o",
    "a",
    "d",
    "obj",
    "lib",
    "bc",
    "ll",
    "ts",
    "tsx",
    "js",
    "jsx",
    "mjs",
    "cjs",
    "py",
    "pyc",
    "pyo",
    "pyi",
    "ipynb",
    "swift",
    "swiftmodule",
    "swiftdoc",
    "m",
    "mm",
    "cpp",
    "cc",
    "cxx",
    "c",
    "h",
    "hpp",
    "hh",
    "hxx",
    "go",
    "java",
    "class",
    "kt",
    "kts",
    "scala",
    "cs",
    "fs",
    "vb",
    "rb",
    "php",
    "lua",
    "zig",
    "nim",
    "ex",
    "exs",
    "erl",
    "hs",
    "ml",
    "mli",
    "clj",
    "cljs",
    "dart",
    "vue",
    "svelte",
    "astro",
    "html",
    "htm",
    "css",
    "scss",
    "sass",
    "less",
    "sh",
    "bash",
    "zsh",
    "fish",
    "ps1",
    "bat",
    "cmd",
    "sql",
    "graphql",
    "gql",
    "proto",
    "wasm",
    "wat",
    "cmake",
    "mk",
    "gradle",
    "xcodeproj",
    "xcworkspace",
    "pbxproj",
    "nib",
    "storyboard",
    "xib",
    "metal",
    "metallib",
    "glsl",
    "hlsl",
    "wgsl",
    "spv",
    "pdb",
    "dsym",
    "map",
    "lock",
    "diff",
    "patch",
];
pub(super) const EXT_DOCUMENT: &[&str] = &[
    "pdf",
    "md",
    "markdown",
    "mdx",
    "txt",
    "rtf",
    "rtfd",
    "doc",
    "docx",
    "xls",
    "xlsx",
    "ppt",
    "pptx",
    "odt",
    "ods",
    "odp",
    "pages",
    "numbers",
    "key",
    "epub",
    "mobi",
    "azw3",
    "djvu",
    "json",
    "jsonl",
    "jsonc",
    "ndjson",
    "yaml",
    "yml",
    "toml",
    "xml",
    "plist",
    "ini",
    "cfg",
    "conf",
    "env",
    "properties",
    "csv",
    "tsv",
    "parquet",
    "arrow",
    "feather",
    "avro",
    "orc",
    "hdf5",
    "h5",
    "nc",
    "mat",
    "npy",
    "npz",
    "sqlite",
    "sqlite3",
    "db",
    "db3",
    "mdb",
    "accdb",
    "realm",
    "ldb",
    "sst",
    "wal",
    "log",
    "tex",
    "bib",
    "org",
    "rst",
    "adoc",
    "ics",
    "vcf",
    "eml",
    "msg",
    "mbox",
    "har",
    "srt",
    "ass",
    "vtt",
    "chm",
    "xps",
];
pub(super) const EXT_DISK_IMAGE: &[&str] = &[
    "dmg", "iso", "img", "qcow", "qcow2", "cdr", "toast", "ipsw", "nrg", "mdf", "mds", "cue",
    "wim", "esd", "swm", "squashfs", "sfs", "udif", "flp", "ima", "b5i", "cdi", "daa", "uif",
];
pub(super) const EXT_VIRTUAL_DISK: &[&str] = &[
    "hds",
    "vmdk",
    "vdi",
    "vhd",
    "vhdx",
    "sparseimage",
    "sparsebundle",
    "pvm",
    "hdd",
    "ovf",
    "ova",
    "vmem",
    "vmsn",
    "vmss",
    "vmx",
    "nvram",
    "avhd",
    "avhdx",
    "vbox",
    "utm",
    "qed",
    "vmc",
    "vmxf",
    "pvmp",
];
pub(super) const EXT_AI_MODEL: &[&str] = &[
    "gguf",
    "ggml",
    "safetensors",
    "onnx",
    "pt",
    "pth",
    "ckpt",
    "mlmodel",
    "mlpackage",
    "mlmodelc",
    "tflite",
    "pb",
    "keras",
    "engine",
    "trt",
    "plan",
    "mlx",
    "lora",
    "tokenizer",
    "bpe",
    "spm",
    "model",
    "weights",
    "caffemodel",
    "mar",
    "pte",
    "openvino",
    "ncnn",
    "mnn",
    "coreml",
];
pub(super) const EXT_APP_BINARY: &[&str] = &[
    "app",
    "pkg",
    "mpkg",
    "bin",
    "framework",
    "xcframework",
    "bundle",
    "kext",
    "dext",
    "appex",
    "xpc",
    "plugin",
    "qlgenerator",
    "prefpane",
    "saver",
    "dylib",
    "so",
    "dll",
    "exe",
    "msi",
    "elf",
    "macho",
    "node",
    "pyd",
    "ipa",
    "apk",
    "appimage",
    "com",
    "sys",
    "drv",
    "ocx",
    "scr",
];
pub(super) const EXT_GAME_PACK: &[&str] = &[
    "pak", "vpk", "ucas", "utoc", "uasset", "umap", "upk", "uexp", "ubulk", "wad", "pk3", "pk4",
    "bsa", "ba2", "esm", "esp", "esl", "rpf", "arc", "forge", "dat", "unity3d", "assets", "ress",
    "resource", "pck", "nca", "nsp", "xci", "cia", "nds", "gba", "nes", "sfc", "rom", "chd", "cso",
    "rvz", "fbx", "glb", "gltf", "usd", "usda", "usdc", "usdz", "blend", "c4d", "ma", "mb", "max",
    "stl", "ply", "dae", "abc", "vdb", "b3d", "md5mesh", "nif",
];

/// Format a slice of normalized extensions into clean space-separated `.ext` tokens.
#[must_use]
pub fn format_extensions(exts: &[&str]) -> String {
    let mut out = String::new();
    for (i, ext) in exts.iter().enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push('.');
        out.push_str(ext);
    }
    out
}

/// Parse a free-form user extension list (spaces, commas, semicolons, newlines, with or without
/// leading `.`, ignoring `#` / `//` comments and invalid tokens) into deduplicated lowercase names.
#[must_use]
pub fn parse_extensions(raw: &str) -> Vec<String> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for line in raw.lines() {
        let code = line.split('#').next().unwrap_or("");
        let code = code.split("//").next().unwrap_or("");
        for token in code.split(|c: char| c.is_ascii_whitespace() || matches!(c, ',' | ';' | '|')) {
            let trimmed = token.trim().trim_start_matches('.').trim_end_matches('.');
            if trimmed.is_empty()
                || trimmed.len() > 32
                || !trimmed
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'+'))
            {
                continue;
            }
            let lower = trimmed.to_ascii_lowercase();
            if seen.insert(lower.clone()) {
                out.push(lower);
            }
        }
    }
    out
}

/// Format a short single-line preview of the first few extensions for collapsed category rows.
#[must_use]
pub fn preview_extension_tokens(exts: &[String], empty_label: &str) -> String {
    if exts.is_empty() {
        return empty_label.to_owned();
    }
    let show = exts.len().min(4);
    let mut out = String::new();
    for (i, ext) in exts.iter().take(show).enumerate() {
        if i > 0 {
            out.push(' ');
        }
        out.push('.');
        out.push_str(ext);
    }
    if exts.len() > show {
        write!(out, "  +{}", exts.len() - show).expect("write to String");
    }
    out
}
