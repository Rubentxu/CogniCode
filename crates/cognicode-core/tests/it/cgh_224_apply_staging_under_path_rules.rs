//! CGH-224 — the refactor apply stages under the workspace path rules.
//!
//! What these tests pin:
//!   - A `.cognicode-staging` entry that is a symbolic link to a directory
//!     outside the workspace is neither followed nor removed: nothing
//!     outside is deleted or written, the external sentinel is identical
//!     afterwards, and the planned edit still lands (the old shared
//!     staging tree is not used any more).
//!   - A refusal touches nothing: the sources and the external tree are
//!     the same after it.
//!   - The temporary of an edit is created in exclusive mode next to the
//!     file it replaces, so a name that is already taken — by a file or by
//!     a symbolic link pointing outside — is never opened, truncated or
//!     removed, and the cleanup only ever reaches the apply's own file.
//!   - The publication carries the permission bits the file had: a private
//!     file stays private (0600), an executable one stays executable.
//!   - Metadata the publication would not carry is refused before the
//!     first byte is written.
//!
//! Healthy control: `a_plan_without_a_staging_entry_is_applied_as_planned`.

use cognicode_core::application::analysis_basis::AnalysisBasis;
use cognicode_core::architecture::diagnostic::Severity;
use cognicode_core::refactor::apply::{
    ApplyError, AuthorizationToken, apply, compute_workspace_state_digest,
};
use cognicode_core::refactor::plan::{PlannedEdit, RefactorPlan, Risk, build_plan};

use chrono::Utc;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use tempfile::TempDir;
use uuid::Uuid;

const SENTINEL: &str = "should remain\n";

/// A workspace with one planned edit per file, and a directory outside it
/// that holds an unrelated file.
///
/// With `staging_link` the entry `<workspace>/.cognicode-staging` is a
/// symbolic link to that outside directory, and the plan's own directory
/// there — the one the old staging path would resolve into — carries the
/// sentinel.
struct Scene {
    _tmp: TempDir,
    workspace: PathBuf,
    outside: PathBuf,
    /// Whether the test planted a symbolic link as the staging entry.
    staging_link: bool,
    plan: RefactorPlan,
    token: AuthorizationToken,
}

fn scene(files: &[(&str, &str)], staging_link: bool) -> Scene {
    let tmp = TempDir::new().expect("tempdir");
    let workspace = tmp.path().join("workspace");
    let outside = tmp.path().join("outside");
    fs::create_dir(&workspace).expect("workspace");
    fs::create_dir(&outside).expect("outside");

    let mut affected = Vec::new();
    let mut edits = Vec::new();
    for (name, content) in files {
        let file = workspace.join(name);
        fs::create_dir_all(
            file.parent()
                .expect("a file under the workspace has a directory"),
        )
        .expect("the directory of the source");
        fs::write(&file, content).expect("the source is written");
        affected.push(file.clone());
        edits.push(PlannedEdit {
            file,
            byte_range: 0..0,
            replacement: "edited ".to_string(),
            deterministic: true,
        });
    }
    let plan = build_plan(
        workspace.clone(),
        AnalysisBasis::for_workspace(workspace.clone()),
        affected,
        edits,
        vec![],
        vec![Risk {
            id: "R-test".to_string(),
            description: "test".to_string(),
            evidence: None,
            severity: Severity::Info,
        }],
    )
    .expect("build_plan");

    let external_tree = outside.join(plan.id.to_string());
    fs::create_dir(&external_tree).expect("the external tree");
    fs::write(external_tree.join("unrelated.txt"), SENTINEL).expect("the sentinel");
    if staging_link {
        std::os::unix::fs::symlink(&outside, workspace.join(".cognicode-staging"))
            .expect("the staging entry is a symbolic link");
    }

    Scene {
        _tmp: tmp,
        workspace,
        outside,
        staging_link,
        plan,
        token: AuthorizationToken {
            value: format!("tk-{}", Uuid::new_v4()),
            created_at: Utc::now(),
        },
    }
}

impl Scene {
    fn source(&self, name: &str) -> PathBuf {
        self.workspace.join(name)
    }

    fn sentinel(&self) -> PathBuf {
        self.outside
            .join(self.plan.id.to_string())
            .join("unrelated.txt")
    }

    fn edited(&self, content: &str) -> String {
        format!("edited {content}")
    }

    fn run(&self) -> Result<(), ApplyError> {
        let digest = compute_workspace_state_digest(&self.plan).expect("digest of the original");
        apply(&self.plan, &digest, &self.token, &self.workspace).map(|_| ())
    }

    /// What the tree outside the workspace holds, names only.
    fn outside_entries(&self) -> Vec<String> {
        names_in(&self.outside.join(self.plan.id.to_string()))
    }

    /// The apply publishes by rename, so nothing of its own is left
    /// behind: next to the sources only the temporary names the test
    /// planted itself remain, and the staging entry is exactly what the
    /// test left — the link it planted, or nothing.
    fn assert_nothing_of_its_own(&self, planted: &[String]) {
        let link = self.workspace.join(".cognicode-staging");
        if self.staging_link {
            assert!(
                fs::symlink_metadata(&link)
                    .expect("the link the test planted is still there")
                    .file_type()
                    .is_symlink(),
                "the apply does not own that entry, so it does not remove it"
            );
        } else {
            assert!(
                fs::symlink_metadata(&link).is_err(),
                "the apply must not create the old shared staging tree"
            );
        }
        let mut leftovers: Vec<String> = names_in(&self.workspace)
            .into_iter()
            .filter(|name| name.contains(".tmp."))
            .collect();
        leftovers.sort();
        let mut expected = planted.to_vec();
        expected.sort();
        assert_eq!(
            leftovers, expected,
            "the apply must leave no temporary of its own behind"
        );
    }
}

fn read(path: &Path) -> String {
    fs::read_to_string(path)
        .unwrap_or_else(|error| panic!("{} must still be readable: {error}", path.display()))
}

fn mode_of(path: &Path) -> u32 {
    fs::metadata(path)
        .unwrap_or_else(|error| panic!("{} must be there: {error}", path.display()))
        .permissions()
        .mode()
        & 0o7777
}

/// The names of the entries of a directory, sorted.
fn names_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap_or_else(|error| panic!("{} must be a directory: {error}", dir.display()))
        .map(|entry| {
            entry
                .expect("a directory entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

// ---------------------------------------------------------------------------
// Healthy control
// ---------------------------------------------------------------------------

/// With no staging entry at all, a plan of two files is applied as planned.
/// This is the control: it is green before and after the fix, so the red of
/// the other tests belongs to the defect and not to the fixture.
#[test]
fn a_plan_without_a_staging_entry_is_applied_as_planned() {
    let scene = scene(&[("a.rs", "hello world"), ("src/b.rs", "second")], false);

    scene.run().expect("the planned edits are published");

    assert_eq!(read(&scene.source("a.rs")), scene.edited("hello world"));
    assert_eq!(read(&scene.source("src/b.rs")), scene.edited("second"));
}

// ---------------------------------------------------------------------------
// AC-1 — a symbolic link in the staging entry is neither followed nor removed
// ---------------------------------------------------------------------------

/// The counterexample: `<workspace>/.cognicode-staging` points outside.
/// The old apply resolved `<staging>/<plan-id>` through it, removed the
/// external tree with everything in it, created it again and wrote the
/// stage there.
#[test]
fn a_symbolic_link_in_the_staging_entry_is_neither_followed_nor_removed() {
    let scene = scene(&[("a.rs", "hello world")], true);

    scene.run().expect("the planned edit is published");

    // The edit lands: the apply did not need the old staging tree.
    assert_eq!(read(&scene.source("a.rs")), scene.edited("hello world"));
    // Nothing outside was deleted or written.
    assert_eq!(
        read(&scene.sentinel()),
        SENTINEL,
        "the external sentinel must be identical"
    );
    assert_eq!(
        scene.outside_entries(),
        vec!["unrelated.txt".to_string()],
        "nothing may be created in the external tree"
    );
    let link = scene.workspace.join(".cognicode-staging");
    assert!(
        fs::symlink_metadata(&link)
            .expect("the link is still there")
            .file_type()
            .is_symlink(),
        "the apply does not own that entry, so it does not remove it"
    );
}

/// A refusal is a refusal before any input or output: with the staging
/// entry pointing outside, a plan the apply refuses leaves the sources,
/// the link and the external tree exactly as they were.
#[test]
fn a_refusal_touches_neither_the_sources_nor_the_external_tree() {
    let scene = scene(&[("a.rs", "hello world"), ("s.rs", "setuid")], true);
    fs::set_permissions(scene.source("s.rs"), fs::Permissions::from_mode(0o4755))
        .expect("the setuid bit is set");

    let refusal = scene.run().expect_err("the apply refuses the whole batch");

    assert_eq!(read(&scene.source("a.rs")), "hello world");
    assert_eq!(read(&scene.source("s.rs")), "setuid");
    assert_eq!(mode_of(&scene.source("s.rs")), 0o4755);
    assert_eq!(read(&scene.sentinel()), SENTINEL);
    assert_eq!(scene.outside_entries(), vec!["unrelated.txt".to_string()]);
    scene.assert_nothing_of_its_own(&[]);
    // The refusal names the file it is about.
    assert!(
        refusal.to_string().contains("s.rs"),
        "the refusal must name the file it is about, got: {refusal}"
    );
}

// ---------------------------------------------------------------------------
// AC-2 — the temporary is exclusive, and the cleanup reaches only its own file
// ---------------------------------------------------------------------------

/// Every name the apply could use for its temporary is already taken: by
/// files that belong to somebody else and, last, by a symbolic link to the
/// external sentinel. The apply opens none of them, removes none of them,
/// and gives up without touching the source.
///
/// The names are the ones the atomic writer builds
/// (`<name>.tmp.<process>[.attempt]`, sixteen attempts); the test names
/// them on purpose, because the point is that the apply meets names it
/// wants and leaves them alone.
#[test]
fn a_temporary_name_that_is_already_taken_is_never_opened_truncated_or_removed() {
    let scene = scene(&[("a.rs", "hello world")], false);
    let source = scene.source("a.rs");
    let pid = std::process::id();
    let mut squatted = Vec::new();
    for attempt in 0..16 {
        let mut name = source.as_os_str().to_os_string();
        name.push(format!(".tmp.{pid}"));
        if attempt > 0 {
            name.push(format!(".{attempt}"));
        }
        squatted.push(PathBuf::from(name));
    }
    for (attempt, name) in squatted.iter().enumerate() {
        if attempt == 15 {
            std::os::unix::fs::symlink(scene.sentinel(), name).expect("the link squats the name");
        } else {
            fs::write(name, format!("PRECIOUS {attempt}")).expect("the file squats the name");
        }
    }

    let error = scene
        .run()
        .expect_err("with no free name the edit is not published");

    assert!(
        matches!(&error, ApplyError::IoError { path, .. } if *path == source),
        "the refusal must name the file that could not be published, got: {error}"
    );
    assert_eq!(read(&source), "hello world", "the source is untouched");
    for (attempt, name) in squatted.iter().enumerate() {
        if attempt == 15 {
            assert!(
                fs::symlink_metadata(name)
                    .expect("the link is still there")
                    .file_type()
                    .is_symlink(),
                "a name that was a symbolic link stays one"
            );
        } else {
            assert_eq!(
                read(name),
                format!("PRECIOUS {attempt}"),
                "a file that was already there keeps its content"
            );
        }
    }
    assert_eq!(read(&scene.sentinel()), SENTINEL);
}

// ---------------------------------------------------------------------------
// AC-3 — the publication carries the permission bits, or the apply refuses
// ---------------------------------------------------------------------------

#[test]
fn the_publication_keeps_private_and_executable_files_as_they_were() {
    let scene = scene(
        &[("private.rs", "secret"), ("run.sh", "#!/bin/sh\n")],
        false,
    );
    fs::set_permissions(
        scene.source("private.rs"),
        fs::Permissions::from_mode(0o600),
    )
    .expect("the private mode");
    fs::set_permissions(scene.source("run.sh"), fs::Permissions::from_mode(0o755))
        .expect("the executable mode");

    scene.run().expect("the planned edits are published");

    assert_eq!(read(&scene.source("private.rs")), "edited secret");
    assert_eq!(read(&scene.source("run.sh")), "edited #!/bin/sh\n");
    assert_eq!(
        mode_of(&scene.source("private.rs")),
        0o600,
        "a private file must not become readable by others"
    );
    assert_eq!(
        mode_of(&scene.source("run.sh")),
        0o755,
        "an executable file must stay executable"
    );
    scene.assert_nothing_of_its_own(&[]);
}

/// A batch that cannot be completed leaves every file as it was: the file
/// that was already published comes back with its bytes and its mode, and
/// the files that hold the names the apply wanted are not cleaned up as if
/// they were its own.
#[test]
fn a_batch_that_cannot_be_completed_leaves_every_file_as_it_was() {
    let scene = scene(&[("a.rs", "hello world"), ("z.rs", "second")], false);
    fs::set_permissions(scene.source("a.rs"), fs::Permissions::from_mode(0o640))
        .expect("the mode of the file that is published first");
    // The apply goes in path order; the pin makes a change of order fail
    // here instead of turning the rollback into a no-op.
    assert_eq!(scene.plan.edits[0].file, scene.source("a.rs"));
    assert_eq!(scene.plan.edits[1].file, scene.source("z.rs"));
    let mut squatted = Vec::new();
    for attempt in 0..16 {
        let mut name = scene.source("z.rs").as_os_str().to_os_string();
        name.push(format!(".tmp.{}", std::process::id()));
        if attempt > 0 {
            name.push(format!(".{attempt}"));
        }
        squatted.push(PathBuf::from(name));
        fs::write(squatted.last().expect("a name"), "PRECIOUS").expect("the file squats the name");
    }

    scene.run().expect_err("the batch is not published");

    assert_eq!(read(&scene.source("a.rs")), "hello world");
    assert_eq!(mode_of(&scene.source("a.rs")), 0o640);
    assert_eq!(read(&scene.source("z.rs")), "second");
    for name in &squatted {
        assert_eq!(read(name), "PRECIOUS");
    }
    let planted: Vec<String> = squatted
        .iter()
        .map(|name| {
            name.file_name()
                .expect("a file name")
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    scene.assert_nothing_of_its_own(&planted);
}
