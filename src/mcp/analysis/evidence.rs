//! Structural evidence from the existing index. No manifest is opened and
//! output paths need not follow a project's default naming convention.
use super::{Id, Volume};
use fs_index::EntryFlags as Flags;

#[derive(Clone, Copy)]
pub(super) struct Evidence {
    pub category: &'static str,
    pub toolchain: &'static str,
    pub markers: &'static [&'static str],
}

fn evidence(
    category: &'static str,
    toolchain: &'static str,
    markers: &'static [&'static str],
) -> Evidence {
    Evidence {
        category,
        toolchain,
        markers,
    }
}

pub(super) fn visible(v: &Volume, id: Id) -> bool {
    !v.flags(id).intersects(Flags::TRASHED | Flags::IS_SYMLINK)
}

pub(super) fn manifest(name: &[u8]) -> bool {
    matches!(
        name,
        b"Cargo.toml"
            | b"package.json"
            | b"pyproject.toml"
            | b"Pipfile"
            | b"setup.py"
            | b"requirements.txt"
            | b"Package.swift"
            | b"pom.xml"
            | b"build.gradle"
            | b"build.gradle.kts"
            | b"settings.gradle"
            | b"settings.gradle.kts"
            | b"composer.json"
            | b"go.mod"
            | b"pubspec.yaml"
            | b"CMakeLists.txt"
            | b"meson.build"
            | b"WORKSPACE"
            | b"MODULE.bazel"
    ) || [
        b".csproj".as_slice(),
        b".fsproj",
        b".xcodeproj",
        b".xcworkspace",
        b".sln",
    ]
    .iter()
    .any(|ext| name.ends_with(ext))
}

pub(super) fn input(extension: &[u8], name: &[u8]) -> bool {
    matches!(
        extension,
        b"rs"
            | b"ts"
            | b"tsx"
            | b"js"
            | b"jsx"
            | b"mjs"
            | b"vue"
            | b"svelte"
            | b"py"
            | b"go"
            | b"swift"
            | b"c"
            | b"h"
            | b"m"
            | b"mm"
            | b"cc"
            | b"cpp"
            | b"hpp"
            | b"cxx"
            | b"java"
            | b"kt"
            | b"cs"
            | b"fs"
            | b"dart"
            | b"php"
            | b"scala"
            | b"rb"
            | b"zig"
            | b"lua"
            | b"sh"
            | b"cmake"
            | b"metal"
    ) || matches!(
        name,
        b"Cargo.lock"
            | b"package-lock.json"
            | b"pnpm-lock.yaml"
            | b"yarn.lock"
            | b"bun.lock"
            | b"go.sum"
            | b"composer.lock"
            | b"poetry.lock"
            | b"uv.lock"
            | b"pubspec.lock"
            | b"Package.resolved"
    )
}

fn child(v: &Volume, dir: Id, name: &[u8], is_dir: bool) -> Option<Id> {
    v.child(dir, name)
        .filter(|&id| v.is_dir(id) == is_dir && visible(v, id))
}

fn directory(v: &Volume, dir: Id, name: &[u8]) -> bool {
    child(v, dir, name, true).is_some()
}

fn file(v: &Volume, dir: Id, name: &[u8]) -> bool {
    child(v, dir, name, false).is_some()
}

fn python_layout(v: &Volume, dir: Id) -> bool {
    let interpreter = child(v, dir, b"bin", true).is_some_and(|bin| file(v, bin, b"activate"));
    interpreter
        && child(v, dir, b"lib", true).is_some_and(|lib| {
            v.children(lib).any(|id| {
                v.is_dir(id)
                    && visible(v, id)
                    && v.name(id).starts_with(b"python")
                    && directory(v, id, b"site-packages")
            })
        })
}

pub(super) fn node_package(v: &Volume, id: Id) -> bool {
    file(v, id, b"package.json")
        || (v.name(id).starts_with(b"@")
            && v.children(id).take(64).any(|package| {
                v.is_dir(package) && visible(v, package) && file(v, package, b"package.json")
            }))
}

pub(super) fn node_store(v: &Volume, id: Id) -> bool {
    file(v, id, b".package-lock.json")
        || file(v, id, b".modules.yaml")
        || file(v, id, b".yarn-integrity")
        || directory(v, id, b".bin")
}

pub(super) fn identify(v: &Volume, dir: Id, marker: Id, name: &[u8]) -> Option<Evidence> {
    let folder = |name: &[u8]| directory(v, dir, name);
    let has = |name: &[u8]| file(v, dir, name);
    let item = match (v.is_dir(marker), name) {
        (false, b".cargo-lock") if folder(b"deps") && folder(b".fingerprint") => {
            evidence("build", "cargo", &[".cargo-lock", "deps/", ".fingerprint/"])
        }
        (false, b"pyvenv.cfg") if python_layout(v, dir) => evidence(
            "environment",
            "python",
            &["pyvenv.cfg", "bin/activate", "lib/python*/site-packages/"],
        ),
        (false, b"CMakeCache.txt")
            if folder(b"CMakeFiles")
                && (has(b"Makefile") || has(b"build.ninja") || has(b"cmake_install.cmake")) =>
        {
            evidence(
                "build",
                "cmake",
                &["CMakeCache.txt", "CMakeFiles/", "generated build rules"],
            )
        }
        (false, b"build.ninja") if folder(b"meson-info") && folder(b"meson-private") => evidence(
            "build",
            "meson",
            &["build.ninja", "meson-info/", "meson-private/"],
        ),
        (false, b".ninja_log")
            if has(b"build.ninja")
                && has(b".ninja_deps")
                && !has(b"CMakeCache.txt")
                && !folder(b"meson-info") =>
        {
            evidence(
                "build",
                "ninja",
                &["build.ninja", ".ninja_log", ".ninja_deps"],
            )
        }
        (true, b"Intermediates.noindex") if folder(b"Products") => {
            evidence("build", "xcode", &["Intermediates.noindex/", "Products/"])
        }
        (false, b"workspace-state.json")
            if folder(b"checkouts") && (folder(b"repositories") || folder(b"artifacts")) =>
        {
            evidence(
                "build",
                "swiftpm",
                &["workspace-state.json", "checkouts/", "SwiftPM storage"],
            )
        }
        _ => return package_output(v, dir, marker, name),
    };
    Some(item)
}

fn package_output(v: &Volume, dir: Id, marker: Id, name: &[u8]) -> Option<Evidence> {
    let folder = |name: &[u8]| directory(v, dir, name);
    let has = |name: &[u8]| file(v, dir, name);
    let item = match (v.is_dir(marker), name) {
        (true, b"maven-status")
            if folder(b"classes")
                && (folder(b"generated-sources") || folder(b"maven-archiver")) =>
        {
            evidence(
                "build",
                "maven",
                &["maven-status/", "classes/", "Maven generated files"],
            )
        }
        (true, b"classes")
            if folder(b"tmp") && (folder(b"generated") || folder(b"kotlin") || folder(b"libs")) =>
        {
            evidence(
                "build",
                "gradle",
                &["classes/", "tmp/", "Gradle output layout"],
            )
        }
        (false, b"project.assets.json") if has(b"project.nuget.cache") => evidence(
            "build",
            "dotnet",
            &["project.assets.json", "project.nuget.cache"],
        ),
        (false, b"build-manifest.json") if folder(b"server") && folder(b"static") => evidence(
            "build",
            "nextjs",
            &["build-manifest.json", "server/", "static/"],
        ),
        (false, b"package_config.json") if has(b"package_graph.json") => evidence(
            "cache",
            "dart",
            &["package_config.json", "package_graph.json"],
        ),
        (true, b"composer")
            if has(b"autoload.php")
                && (file(v, marker, b"installed.json") || file(v, marker, b"installed.php")) =>
        {
            evidence(
                "dependencies",
                "composer",
                &["autoload.php", "composer/installed.*"],
            )
        }
        (false, b".modules.yaml") if folder(b".pnpm") => {
            evidence("dependencies", "pnpm", &[".modules.yaml", ".pnpm/"])
        }
        (false, b"CACHEDIR.TAG")
            if folder(b"v") && has(b"README.md") && v.name(dir) == b".pytest_cache" =>
        {
            evidence("cache", "pytest", &["CACHEDIR.TAG", "v/", "README.md"])
        }
        _ => return None,
    };
    Some(item)
}

pub(super) fn contextual(
    v: &Volume,
    id: Id,
    owner: Option<Id>,
    packages: usize,
    bytecode: bool,
) -> Option<Evidence> {
    if packages > 0 && node_store(v, id) {
        let tool = if file(v, id, b".package-lock.json") {
            "npm"
        } else if file(v, id, b".yarn-integrity") {
            "yarn"
        } else {
            "node"
        };
        return Some(evidence(
            "dependencies",
            tool,
            &[
                "package manager metadata or .bin/",
                "installed package manifests",
            ],
        ));
    }
    if let Some(project) = owner {
        if bytecode && v.name(id) == b"__pycache__" {
            return Some(evidence(
                "cache",
                "python",
                &["project marker", "__pycache__/", "*.pyc"],
            ));
        }
        if v.name(id) == b"vendor"
            && file(v, project, b"go.mod")
            && file(v, id, b"modules.txt")
            && v.child_count(id) > 1
        {
            return Some(evidence(
                "dependencies",
                "go",
                &["go.mod", "vendor/modules.txt", "vendored entries"],
            ));
        }
        if packages >= 2 && v.name(id) == b"node_modules" && file(v, project, b"package.json") {
            return Some(evidence(
                "dependencies",
                "node",
                &["package.json", "multiple installed package manifests"],
            ));
        }
    }
    None
}
