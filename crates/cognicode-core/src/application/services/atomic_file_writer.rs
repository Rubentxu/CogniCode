//! Una escritura que deja el fichero entero o no lo deja.
//!
//! El destino no se toca hasta que el contenido nuevo está escrito y
//! durable; el cambio de nombre es lo que lo publica. Si algo falla antes,
//! el temporal desaparece y el destino sigue como estaba.
//!
//! Tres garantías, y las tres se sostienen sin depender de que alguien se
//! acuerde de limpiar:
//!
//! - El temporal se **crea en exclusiva**: un nombre que ya existe no se
//!   abre ni se trunca, se busca el siguiente.
//! - El temporal **se borra solo** en cualquier camino que no llegue al
//!   cambio de nombre, porque la limpieza está en `Drop`.
//! - The content is **durable** before the destination exists: the file
//!   is synchronized before the rename, and the directory after it (see
//!   [The level of durability](#the-level-of-durability)).
//!
//! [`AtomicFileWriter::create_private`] adds two more. The temporary **is
//! born private**: where files carry permission bits, only its owner can
//! read it from the moment it exists, so there is no window in which
//! somebody else reads a half-written content. And the destination is
//! published **with the permission bits it is given**, in the same rename
//! that publishes its bytes.
//!
//! And the limits this type does NOT cross, because they are different
//! guarantees: what is guaranteed here is **atomic publication** — the
//! destination changes at once, it is never seen half-written, not even
//! with two writers publishing at the same time (measured in
//! `two_concurrent_writers_publish_whole_files.rs`). What is not
//! guaranteed here is the **conditional update**: that a version another
//! writer changed is not overwritten. The rename is the last to arrive,
//! and between the version judgment the caller makes and this rename
//! there is a window that no lock of this type closes. Whoever needs
//! "do not overwrite a changed version" decides and checks it upstream
//! (the double judgment in `file_operations`), knowing that there the
//! guarantee is best-effort; putting a lock here would promise what the
//! rename alone, without an owner of the version, does not give.
//!
//! It does not solve an **adversarial change of directories** either: the
//! exclusive creation protects the name of the temporary, not the
//! directory that holds it. That the directory is the one that was judged
//! is the caller's business, before the writer is created.
//!
//! And the publication is **a new file**: it carries the permission bits
//! it is given, and nothing else. Not the owner, not access control
//! lists, not extended attributes.
//! [`AtomicFileWriter::carried_permissions`] says what of an existing
//! file can be carried and what cannot.
//!
//! # The level of durability
//!
//! When `commit` returns `Ok`, the new bytes are on the disk — were they
//! not, the synchronization of the temporary would have failed, and
//! `commit` with it — and the destination already has the new name. What
//! it does not guarantee is that the new **name** survives a power cut.
//! The directory is synchronized after the rename, and the result of that
//! synchronization is not judged: some file systems do not support it,
//! and on some platforms a directory cannot even be opened, and treating
//! its refusal as a failure of the publication would declare unwritten a
//! write that already happened. So a power cut right after publishing can
//! leave the destination with its previous content although `commit` said
//! `Ok`. It never leaves a half-written file.

use std::fs::{self, File, Metadata, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Cuántos nombres prueba el escritor antes de rendirse.
///
/// Cada intento es un nombre distinto; el contador está en el proceso, así
/// que el número de intentos está acotado y el error que sale dice por qué.
const MAX_TEMP_ATTEMPTS: u32 = 16;

/// The permission bits a publication carries over from the file it
/// replaces: read, write and execute, for the owner, the group and the
/// others.
const CARRIED_MODE_BITS: u32 = 0o777;

/// The bits that make a file privileged: setuid, setgid and sticky.
const PRIVILEGE_MODE_BITS: u32 = 0o7000;

/// The permission bits a private temporary is born with: its owner only.
const PRIVATE_TEMP_MODE: u32 = 0o600;

/// El nombre del temporal para un intento dado.
///
/// El nombre lleva el identificador del proceso, de modo que dos procesos
/// distintos no se pisan, y el intento, de modo que dos escrituras del
/// mismo proceso tampoco.
fn temp_path_for(target: &Path, attempt: u32) -> PathBuf {
    let mut name = target.as_os_str().to_os_string();
    name.push(format!(".tmp.{}", std::process::id()));
    if attempt > 0 {
        name.push(format!(".{attempt}"));
    }
    PathBuf::from(name)
}

/// What a file has and a publication would not carry over.
///
/// The publication is a new file: it carries the bytes and the permission
/// bits it is given, and it is born of whoever publishes. The two variants
/// are the two things an existing file can have and that the new file
/// would not inherit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotCarried {
    /// The file has setuid, setgid or sticky set. A new file with those
    /// bits would be a privileged file created by whoever publishes, so
    /// the file is refused rather than created again.
    PrivilegeBits(u32),
    /// The file belongs to another owner or group than the one the
    /// published file would belong to.
    Ownership {
        found: (u32, u32),
        published: (u32, u32),
    },
}

impl std::fmt::Display for NotCarried {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            NotCarried::PrivilegeBits(bits) => write!(
                f,
                "the file has the setuid, setgid or sticky bit set (mode bits {bits:04o}) and \
                 the published file is a new file: it is refused rather than published privileged"
            ),
            NotCarried::Ownership { found, published } => write!(
                f,
                "the file belongs to uid={} gid={} and the published file would belong to \
                 uid={} gid={}: the owner of a published file is not carried over",
                found.0, found.1, published.0, published.1
            ),
        }
    }
}

/// Un fichero que se escribe entero o no se escribe.
///
/// El temporal se crea en exclusiva, se escribe, se sincroniza, y sólo
/// entonces el cambio de nombre lo publica. Si el escritor se suelta sin
/// publicar —porque una escritura falló, o porque el cambio de nombre
/// falló—, el temporal se borra.
pub struct AtomicFileWriter {
    target: PathBuf,
    temp: PathBuf,
    file: Option<File>,
    committed: bool,
    /// The permission bits the destination is published with, when they
    /// were given.
    published_mode: Option<u32>,
}

impl AtomicFileWriter {
    /// Prepara la escritura: un temporal junto al destino, en exclusiva.
    ///
    /// Si ya hay un fichero con ese nombre, no se abre: se busca el
    /// siguiente nombre libre, y el fichero que estaba ahí conserva su
    /// contenido.
    pub fn create(target: &Path) -> io::Result<Self> {
        Self::create_with(target, None)
    }

    /// Prepares a write whose temporary is born private.
    ///
    /// The temporary is created in exclusive mode, as
    /// [`AtomicFileWriter::create`] does, and with permission for its
    /// owner only from the moment it exists. The destination is published
    /// with the permission bits `mode`, in the same rename that publishes
    /// its bytes: the destination is never seen with permissions that are
    /// not its own.
    ///
    /// Where files carry no permission bits the temporary is created as
    /// `create` does, and `mode` is not applied.
    pub fn create_private(target: &Path, mode: u32) -> io::Result<Self> {
        Self::create_with(target, Some(mode))
    }

    fn create_with(target: &Path, published_mode: Option<u32>) -> io::Result<Self> {
        for attempt in 0..MAX_TEMP_ATTEMPTS {
            let temp = temp_path_for(target, attempt);
            match open_exclusive(&temp, published_mode.is_some()) {
                Ok(file) => {
                    return Ok(Self {
                        target: target.to_path_buf(),
                        temp,
                        file: Some(file),
                        committed: false,
                        published_mode,
                    });
                }
                Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
        Err(io::Error::new(
            io::ErrorKind::AlreadyExists,
            format!(
                "no free temporary name for {} after {} attempts",
                target.display(),
                MAX_TEMP_ATTEMPTS
            ),
        ))
    }

    /// The permission bits of an existing file that a publication carries
    /// over, when it can carry what the file has.
    ///
    /// `published_as` is the owner and the group the published file will
    /// belong to, when the platform knows it. A file of another owner is
    /// refused: the published one is born of whoever publishes, and
    /// keeping the permission bits of somebody else's file does not keep
    /// whose it is. A privileged file is refused too.
    ///
    /// What this does not look at: access control lists and the other
    /// extended attributes. They are not carried and they are not seen
    /// here, so an `Ok` says nothing about them.
    pub(crate) fn carried_permissions(
        metadata: &Metadata,
        published_as: Option<(u32, u32)>,
    ) -> Result<u32, NotCarried> {
        #[cfg(unix)]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};

            let mode = metadata.permissions().mode();
            if mode & PRIVILEGE_MODE_BITS != 0 {
                return Err(NotCarried::PrivilegeBits(mode & PRIVILEGE_MODE_BITS));
            }
            if let Some(published) = published_as {
                let found = (metadata.uid(), metadata.gid());
                if found != published {
                    return Err(NotCarried::Ownership { found, published });
                }
            }
            // The privilege bits are zero here, so the carried bits are
            // the permission bits and nothing else.
            Ok(mode & CARRIED_MODE_BITS)
        }
        #[cfg(not(unix))]
        {
            let _ = (metadata, published_as);
            Ok(0)
        }
    }

    /// The owner and the group a file published in `dir` would be born
    /// with, when the platform knows it.
    ///
    /// On Linux it is the effective user of the process and its effective
    /// group; or the group of the directory, when the directory is setgid
    /// and hands it down to the files born in it. `/proc/self` is the
    /// process's own directory and belongs to its effective identity.
    /// Outside Linux the standard library does not give the identity of
    /// the process, and the answer is `None`: the owner is neither judged
    /// nor carried.
    pub(crate) fn published_identity(dir: &Path) -> io::Result<Option<(u32, u32)>> {
        #[cfg(target_os = "linux")]
        {
            use std::os::unix::fs::{MetadataExt, PermissionsExt};

            let me = std::fs::metadata("/proc/self")?;
            let directory = std::fs::metadata(dir)?;
            let group = if directory.permissions().mode() & 0o2000 != 0 {
                directory.gid()
            } else {
                me.gid()
            };
            Ok(Some((me.uid(), group)))
        }
        #[cfg(not(target_os = "linux"))]
        {
            let _ = dir;
            Ok(None)
        }
    }

    /// Escribe el contenido y lo hace durable.
    ///
    /// La sincronización va aquí, antes de que el destino exista: cuando el
    /// cambio de nombre llegue, el contenido ya está en el disco.
    pub fn write(&mut self, bytes: &[u8]) -> io::Result<()> {
        let file = self
            .file
            .as_mut()
            .ok_or_else(|| io::Error::other("the temporary file is already closed"))?;
        file.write_all(bytes)?;
        file.sync_all()
    }

    /// Publishes the temporary with a rename and synchronizes the
    /// directory.
    ///
    /// The rename is what makes the destination change at once: nobody
    /// sees a half-written file. The synchronization of the directory is
    /// what makes the change survive a power cut; what it covers and what
    /// it does not is the level of durability of the module.
    pub fn commit(mut self) -> io::Result<()> {
        if let Some(file) = self.file.as_mut() {
            file.sync_all()?;
            set_published_mode(file, self.published_mode)?;
        }
        // The handle is closed before the rename: on some platforms a file
        // that is still open cannot be replaced.
        self.file = None;
        fs::rename(&self.temp, &self.target)?;
        self.committed = true;
        sync_directory(&self.target);
        Ok(())
    }
}

impl Drop for AtomicFileWriter {
    /// Lo que no se publicó no se queda en el disco.
    fn drop(&mut self) {
        if !self.committed {
            let _ = fs::remove_file(&self.temp);
        }
    }
}

/// Opens the temporary in exclusive mode: a name that already exists is
/// not opened.
///
/// When the publication carries permission bits, the temporary is born
/// private: the permissions are set at creation, not afterwards, because
/// afterwards there would be a window in which somebody else could read
/// what is being written.
fn open_exclusive(temp: &Path, private: bool) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    if private {
        born_private(&mut options);
    }
    options.open(temp)
}

/// Where files carry permission bits, a private temporary has them from
/// the moment it exists: its owner only.
#[cfg(unix)]
fn born_private(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;

    options.mode(PRIVATE_TEMP_MODE);
}

#[cfg(not(unix))]
fn born_private(_options: &mut OpenOptions) {}

/// Leaves in the temporary, before it is published, the permission bits
/// the destination must end up with.
///
/// It goes before the rename on purpose: the rename publishes the bytes
/// and the permissions at once. Where files carry no permission bits
/// there is nothing to set.
fn set_published_mode(file: &File, mode: Option<u32>) -> io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;

        if let Some(mode) = mode {
            file.set_permissions(fs::Permissions::from_mode(mode))?;
        }
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = (file, mode);
        Ok(())
    }
}

/// Synchronizes the directory that holds the destination, at best.
///
/// It is what makes the rename survive a power cut: the new name has to
/// be on the disk, not only the content. The result is not judged — not
/// that the directory cannot be opened, not that the synchronization
/// fails — because the write already happened and a failure here does not
/// undo it. The level of durability of the module says what that means.
fn sync_directory(path: &Path) {
    if let Some(parent) = path.parent()
        && let Ok(dir) = File::open(parent)
    {
        let _ = dir.sync_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use std::os::unix::fs::{MetadataExt, PermissionsExt};
    use tempfile::TempDir;

    fn target_in(dir: &TempDir) -> PathBuf {
        dir.path().join("destino.txt")
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        fs::metadata(path)
            .expect("the file is there")
            .permissions()
            .mode()
            & 0o7777
    }

    #[test]
    fn el_temporal_se_crea_en_exclusiva_y_no_trunca_lo_que_ya_estaba() {
        let dir = TempDir::new().expect("a temporary directory");
        let target = target_in(&dir);

        // A file that is already there with the name the writer wants.
        let squatted = temp_path_for(&target, 0);
        fs::write(&squatted, "PRECIOUS").expect("the squatted file is written");

        let writer = AtomicFileWriter::create(&target).expect("the writer is created");
        assert_ne!(
            writer.temp,
            squatted.as_path(),
            "the writer must not use a name that is already taken"
        );
        assert_eq!(
            fs::read_to_string(&squatted).expect("the squatted file is readable"),
            "PRECIOUS",
            "a file that was already there must not be truncated"
        );
        writer.commit().expect("the write is published");
    }

    #[test]
    fn lo_que_no_se_publica_no_se_queda_en_el_disco() {
        let dir = TempDir::new().expect("a temporary directory");
        let target = target_in(&dir);

        let temp = {
            let mut writer = AtomicFileWriter::create(&target).expect("the writer is created");
            writer.write(b"contenido").expect("the content is written");
            writer.temp.to_path_buf()
        };

        assert!(
            !temp.exists(),
            "a writer that is dropped without publishing must leave nothing behind"
        );
        assert!(!target.exists(), "the target was never published");
    }

    #[test]
    fn un_cambio_de_nombre_fallido_no_deja_temporal() {
        let dir = TempDir::new().expect("a temporary directory");
        // The target is a directory, so the rename cannot succeed.
        let target = dir.path().join("ocupado");
        fs::create_dir(&target).expect("the directory is created");

        let mut writer = AtomicFileWriter::create(&target).expect("the writer is created");
        let temp = writer.temp.to_path_buf();
        writer.write(b"contenido").expect("the content is written");
        assert!(
            writer.commit().is_err(),
            "renaming a file over a directory must fail"
        );
        assert!(!temp.exists(), "the temporary file must be gone");
    }

    #[test]
    fn publicar_deja_el_destino_con_el_contenido_y_sin_temporal() {
        let dir = TempDir::new().expect("a temporary directory");
        let target = target_in(&dir);

        let mut writer = AtomicFileWriter::create(&target).expect("the writer is created");
        let temp = writer.temp.to_path_buf();
        writer.write(b"contenido").expect("the content is written");
        writer.commit().expect("the write is published");

        assert_eq!(
            fs::read_to_string(&target).expect("the target is readable"),
            "contenido"
        );
        assert!(!temp.exists(), "the temporary file must be gone");
    }

    #[test]
    fn un_destino_que_no_existe_todavia_se_puede_publicar() {
        let dir = TempDir::new().expect("a temporary directory");
        let target = target_in(&dir);

        let mut writer = AtomicFileWriter::create(&target).expect("the writer is created");
        writer.write(b"nuevo").expect("the content is written");
        writer.commit().expect("the write is published");

        assert_eq!(
            fs::read_to_string(&target).expect("the target is readable"),
            "nuevo"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_private_temporary_is_private_from_the_moment_it_exists() {
        let dir = TempDir::new().expect("a temporary directory");
        let target = target_in(&dir);

        let mut writer =
            AtomicFileWriter::create_private(&target, 0o755).expect("the writer is created");
        assert_eq!(
            mode_of(&writer.temp),
            0o600,
            "nobody else reads a content that is not published yet"
        );
        writer.write(b"contenido").expect("the content is written");
        writer.commit().expect("the write is published");

        assert_eq!(
            mode_of(&target),
            0o755,
            "the destination is published with the mode it was given"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_on_the_temporary_name_is_not_followed() {
        let dir = TempDir::new().expect("a temporary directory");
        let target = target_in(&dir);
        let sentinel = dir.path().join("ajeno.txt");
        fs::write(&sentinel, "AJENO").expect("the sentinel is written");
        // Somebody else left a symbolic link where the writer wants its
        // temporary.
        let squatted = temp_path_for(&target, 0);
        std::os::unix::fs::symlink(&sentinel, &squatted).expect("the link is created");

        let mut writer =
            AtomicFileWriter::create_private(&target, 0o644).expect("the writer is created");
        assert_ne!(
            writer.temp,
            squatted.as_path(),
            "the writer must not use a name that is already taken"
        );
        writer.write(b"contenido").expect("the content is written");
        writer.commit().expect("the write is published");

        assert_eq!(
            fs::read_to_string(&sentinel).expect("the sentinel is readable"),
            "AJENO",
            "a link that squats the name must not be followed"
        );
        assert!(
            fs::symlink_metadata(&squatted)
                .expect("the link is still there")
                .file_type()
                .is_symlink(),
            "a name that was a symbolic link stays one"
        );
        assert_eq!(
            fs::read_to_string(&target).expect("the target is readable"),
            "contenido"
        );
    }

    #[cfg(unix)]
    #[test]
    fn the_writer_says_what_it_cannot_carry() {
        let dir = TempDir::new().expect("a temporary directory");
        let file = target_in(&dir);
        fs::write(&file, b"x").expect("the file is written");
        fs::set_permissions(&file, fs::Permissions::from_mode(0o640)).expect("the mode");
        let metadata = fs::symlink_metadata(&file).expect("the metadata");
        // A file this process created belongs to its effective identity.
        let me = (metadata.uid(), metadata.gid());

        assert_eq!(
            AtomicFileWriter::carried_permissions(&metadata, Some(me)),
            Ok(0o640)
        );
        assert_eq!(
            AtomicFileWriter::carried_permissions(&metadata, None),
            Ok(0o640),
            "where the identity is unknown only the bits are judged"
        );
        for published in [(me.0 + 1, me.1), (me.0, me.1 + 1)] {
            assert_eq!(
                AtomicFileWriter::carried_permissions(&metadata, Some(published)),
                Err(NotCarried::Ownership {
                    found: me,
                    published
                }),
                "a file of another owner is refused"
            );
        }

        fs::set_permissions(&file, fs::Permissions::from_mode(0o4755)).expect("the setuid bit");
        let privileged = fs::symlink_metadata(&file).expect("the metadata");
        assert_eq!(
            AtomicFileWriter::carried_permissions(&privileged, Some(me)),
            Err(NotCarried::PrivilegeBits(0o4000))
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_published_in_a_directory_is_born_of_the_process() {
        let dir = TempDir::new().expect("a temporary directory");
        let target = target_in(&dir);
        fs::write(&target, b"x").expect("the file is written");
        let metadata = fs::symlink_metadata(&target).expect("the metadata");

        assert_eq!(
            AtomicFileWriter::published_identity(dir.path()).expect("the identity"),
            Some((metadata.uid(), metadata.gid())),
            "the identity a publication is born with is the one of a file this process created"
        );
    }
}
