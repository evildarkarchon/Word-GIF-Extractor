//! Shared fixtures for the crate's in-crate tests.
//!
//! Every temporary-directory helper, ZIP fixture builder, platform directory-link
//! helper, failing reader adapter and silent observer used by a `#[cfg(test)] mod tests`
//! sibling lives here, so that adding a test never means writing another copy of one.
//!
//! # Why this is a plain `#[cfg(test)]` module
//!
//! Unit tests and integration tests cannot share a plain module: `cfg(test)` is not
//! set when the library is compiled for an integration test, so nothing in here is
//! reachable from `tests/`. The integration side therefore has a second support module
//! of its own, `tests/support/mod.rs`, and a small deliberate overlap between the two —
//! the temporary directory helper, the DOCX builder, the directory-link pair — is
//! expected and accepted. Helpers that look duplicated across `src/` and `tests/` are
//! that overlap, not a leftover of this consolidation.
//!
//! Two ways of removing that overlap were considered and rejected:
//!
//! - A feature-gated support module with the package depending on itself would let
//!   both sides import the same code, but a package listed in its own dependencies
//!   is surprising to every future reader, and the whole benefit is removing one
//!   small duplicated helper. Not worth the confusion.
//! - A separate workspace crate holding the fixtures is the textbook answer, but it
//!   is disproportionate for a single-package repository: it adds a workspace, a
//!   manifest and a build unit to share a few hundred lines of test scaffolding.
//!
//! If either trade-off changes — the repository gains a second package, or the
//! overlap grows past a few helpers — the workspace crate becomes the better option.

use clap::CommandFactory;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::fs;
use std::io::{self, Cursor, Read, Write};
use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::write::SimpleFileOptions;

use crate::Args;
use crate::conversion::{ConversionPolicy, ConversionRequest, ConversionTarget};
use crate::document_extraction_warning::DocumentExtractionWarning;
use crate::document_search_surface::{
    DocumentSearchSurface, DocumentSearchTraversal, InspectedKind, TraversalDepth,
    TraversalFailure, TraversedEntry,
};
use crate::epub_declarations::{EpubDeclarationError, EpubDeclarationSource, EpubDeclarations};
use crate::extraction_run_observation::{ExtractionRunObservation, ExtractionRunObserver};
use crate::image_format::ImageFormat;
use crate::image_write_pipeline::{ImageWritePipeline, ImageWritePolicy};

/// A temporary test path, removed when a passing test drops it.
///
/// A failing test keeps whatever it left at the path: the drop sees the thread
/// unwinding and leaves the tree alone, because a failure is exactly when someone
/// wants to go and look. A passing test's path is removed, directory or file, and
/// nothing having been created there is fine.
///
/// A removal that fails on the success path fails the test, as the trailing
/// `remove_dir_all(...).expect(...)` each test used to end with did, so a passing
/// test cannot quietly leave its tree behind. That is not a check for leaked file
/// handles: the standard library opens files shareable for deletion, and Windows
/// removes such a file while it is still open. Panicking here is safe only because
/// the unwinding case returned first; panicking again while unwinding would abort
/// the whole test process.
///
/// It dereferences to [`Path`], so it can be joined, borrowed and created like the
/// path it wraps; [`Path::to_path_buf`] gives an owned copy where one must move.
#[derive(Debug)]
pub(crate) struct TempTestPath {
    path: PathBuf,
}

impl Deref for TempTestPath {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TempTestPath {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

// Lets `&TempTestPath` convert into a `PathBuf` through the standard library's
// `From<&T: AsRef<OsStr>>`, so call sites taking `impl Into<PathBuf>` accept the
// guard exactly as they accepted the path it replaced.
impl AsRef<OsStr> for TempTestPath {
    fn as_ref(&self) -> &OsStr {
        self.path.as_os_str()
    }
}

impl Drop for TempTestPath {
    /// Removes the path after a passing test, and keeps it after a failing one.
    ///
    /// # Panics
    ///
    /// When the test passed but the path exists and cannot be removed.
    fn drop(&mut self) {
        if std::thread::panicking() {
            return;
        }

        // Metadata of the path itself, not a link target: a test that left a
        // link here wants the link removed, not whatever it points at.
        let removal = match fs::symlink_metadata(&self.path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return,
            Err(error) => Err(error),
            Ok(metadata) if metadata.is_dir() => fs::remove_dir_all(&self.path),
            Ok(_) => fs::remove_file(&self.path),
        };
        if let Err(error) = removal {
            panic!(
                "temporary test path {} should be removable: {error}",
                self.path.display()
            );
        }
    }
}

/// One node in a declared Document search surface.
#[derive(Debug, Clone)]
enum SearchNode {
    File,
    Directory,
    /// A link, whose `None` target is a link whose target is gone.
    Link {
        target: Option<PathBuf>,
    },
    /// An inspectable object that is neither a file nor a directory.
    Other,
}

/// How one declared directory fails when something tries to open it.
#[derive(Debug, Clone)]
struct ListingFailure {
    kind: io::ErrorKind,
    /// Whether a traversal failure names the directory or arrives without a path.
    ///
    /// A pathless failure is what forces Document discovery's nearest-parent
    /// attribution, which no real-filesystem fixture has ever been able to stage.
    reports_path: bool,
}

/// A Document search surface backed by a declared tree rather than the filesystem.
///
/// Every case Document discovery branches on is a value here: a link whose target
/// is gone, a directory that cannot be opened, and an entry that enumerated as a
/// directory but no longer inspects as one. Nothing touches disk, so no test using
/// this surface needs a temporary directory, a symlink, or a teardown.
pub(crate) struct InMemorySearchSurface {
    nodes: BTreeMap<PathBuf, SearchNode>,
    listing_failures: BTreeMap<PathBuf, ListingFailure>,
    unreadable_entries: BTreeMap<PathBuf, io::ErrorKind>,
    inspection_overrides: BTreeMap<PathBuf, Result<InspectedKind, io::ErrorKind>>,
}

impl InMemorySearchSurface {
    /// Creates a surface on which nothing exists.
    pub(crate) fn new() -> Self {
        Self {
            nodes: BTreeMap::new(),
            listing_failures: BTreeMap::new(),
            unreadable_entries: BTreeMap::new(),
            inspection_overrides: BTreeMap::new(),
        }
    }

    /// Declares one regular file.
    pub(crate) fn with_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.nodes.insert(path.into(), SearchNode::File);
        self
    }

    /// Declares one directory.
    pub(crate) fn with_directory(mut self, path: impl Into<PathBuf>) -> Self {
        self.nodes.insert(path.into(), SearchNode::Directory);
        self
    }

    /// Declares one link, or a link whose target is gone when `target` is `None`.
    pub(crate) fn with_link(mut self, path: impl Into<PathBuf>, target: Option<&str>) -> Self {
        self.nodes.insert(
            path.into(),
            SearchNode::Link {
                target: target.map(PathBuf::from),
            },
        );
        self
    }

    /// Declares one inspectable object that is neither a file nor a directory.
    pub(crate) fn with_other(mut self, path: impl Into<PathBuf>) -> Self {
        self.nodes.insert(path.into(), SearchNode::Other);
        self
    }

    /// Declares a directory that classifies normally but cannot be opened.
    ///
    /// This is the shape a directory removed between classification and opening
    /// leaves behind, which the deleted observer-as-filesystem hook used to stage
    /// by removing a real directory from inside a progress callback.
    pub(crate) fn with_listing_failure(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        self.nodes.insert(path.clone(), SearchNode::Directory);
        self.listing_failures.insert(
            path,
            ListingFailure {
                kind: io::ErrorKind::NotFound,
                reports_path: true,
            },
        );
        self
    }

    /// Declares a directory that opens but whose listing fails on one entry.
    ///
    /// Opening a directory and reading one of its entries are separate operations
    /// that fail separately, so a directory traversal can yield a pathless entry
    /// failure after opening the directory. Document discovery reports that failure
    /// against the containing directory and keeps traversing the rest; without this,
    /// only a real filesystem could produce that condition.
    ///
    /// The failing entry is not a node. An entry that never materialises has no
    /// path to inspect — the failure is the only thing observable about it.
    pub(crate) fn with_unreadable_entry(mut self, directory: impl Into<PathBuf>) -> Self {
        let directory = directory.into();
        self.nodes.insert(directory.clone(), SearchNode::Directory);
        self.unreadable_entries
            .insert(directory, io::ErrorKind::PermissionDenied);
        self
    }

    /// Declares a directory whose traversal failure arrives without a path.
    pub(crate) fn with_pathless_listing_failure(mut self, path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        self.nodes.insert(path.clone(), SearchNode::Directory);
        self.listing_failures.insert(
            path,
            ListingFailure {
                kind: io::ErrorKind::PermissionDenied,
                reports_path: false,
            },
        );
        self
    }

    /// Declares a directory that a traversal enumerates but inspection reports as `kind`.
    pub(crate) fn with_stale_directory(
        mut self,
        path: impl Into<PathBuf>,
        kind: InspectedKind,
    ) -> Self {
        let path = path.into();
        self.nodes.insert(path.clone(), SearchNode::Directory);
        self.inspection_overrides.insert(path, Ok(kind));
        self
    }

    /// Declares a directory that a traversal enumerates but inspection fails on.
    pub(crate) fn with_stale_directory_inspection_failure(
        mut self,
        path: impl Into<PathBuf>,
    ) -> Self {
        let path = path.into();
        self.nodes.insert(path.clone(), SearchNode::Directory);
        self.inspection_overrides
            .insert(path, Err(io::ErrorKind::PermissionDenied));
        self
    }

    /// Builds one failure with a non-empty message, as a real inspection would carry.
    fn failure(kind: io::ErrorKind, path: &Path) -> io::Error {
        io::Error::new(kind, format!("declared {kind:?} for {}", path.display()))
    }

    /// Resolves one path through any links, returning the node it names.
    ///
    /// Links are followed wherever they appear, not only in the last position, so
    /// a path below a link resolves the way it would on a filesystem. The bound
    /// stops a link cycle from recursing forever; a cycle resolves to a link node,
    /// which every caller reads as a path that is not usable.
    fn resolve(&self, path: &Path) -> Option<(PathBuf, SearchNode)> {
        let mut resolved = PathBuf::new();
        for component in path.components() {
            resolved.push(component);
            for _ in 0..8 {
                match self.nodes.get(&resolved) {
                    Some(SearchNode::Link { target }) => resolved = target.clone()?,
                    _ => break,
                }
            }
        }
        self.nodes
            .get(&resolved)
            .cloned()
            .map(|node| (resolved, node))
    }

    /// Returns the direct children of one directory, in a stable order.
    ///
    /// Entries are named under `display_root` rather than under the resolved
    /// directory, which is what listing a link reports: the link's own path with
    /// the target's entry names below it.
    fn children(&self, resolved_root: &Path, display_root: &Path) -> Vec<(PathBuf, SearchNode)> {
        self.nodes
            .iter()
            .filter(|(path, _)| path.parent() == Some(resolved_root))
            .filter_map(|(path, node)| {
                let name = path.file_name()?;
                Some((display_root.join(name), node.clone()))
            })
            .collect()
    }

    /// Flattens one directory traversal into the items it yields, in encounter order.
    fn traversal_items(&self, root: &Path, traversal_depth: TraversalDepth) -> Vec<PendingItem> {
        let mut items = Vec::new();
        match self.resolve(root) {
            Some((resolved, SearchNode::Directory)) => {
                self.traverse_into(&resolved, root, 1, traversal_depth, &mut items);
            }
            // A traversal of anything that is not a readable directory fails at its
            // root, in the position the root itself would have occupied.
            _ => items.push(PendingItem {
                listed_directory: root.to_path_buf(),
                item: Err(TraversalFailure::new(
                    0,
                    Some(root.to_path_buf()),
                    Self::failure(io::ErrorKind::NotFound, root),
                )),
            }),
        }
        items
    }

    /// Appends one directory's entries and, when recursive, their descendants to a traversal.
    fn traverse_into(
        &self,
        resolved_root: &Path,
        display_root: &Path,
        child_depth: usize,
        traversal_depth: TraversalDepth,
        items: &mut Vec<PendingItem>,
    ) {
        // Keyed on the resolved directory, because that is what a filesystem
        // opens: a listing declared unopenable still fails when it is reached
        // through a link. The failure itself is reported against the display
        // path, which is the path the traversal actually tried to open.
        if let Some(failure) = self.listing_failures.get(resolved_root) {
            // The failure takes the directory's own depth, so truncating by it
            // leaves the nearest confirmed parent at the top of the caller's stack.
            items.push(PendingItem {
                listed_directory: display_root.to_path_buf(),
                item: Err(TraversalFailure::new(
                    child_depth.saturating_sub(1),
                    failure.reports_path.then(|| display_root.to_path_buf()),
                    Self::failure(failure.kind, display_root),
                )),
            });
            return;
        }

        if let Some(kind) = self.unreadable_entries.get(resolved_root) {
            // Placed ahead of the entries that did materialise, matching
            // error-first ordering and ensuring a test asserting the traversal
            // continued past it has readable entries left to find. Tagged with
            // `display_root` so abandoning a stale directory drops it too.
            items.push(PendingItem {
                listed_directory: display_root.to_path_buf(),
                item: Err(TraversalFailure::new(
                    child_depth,
                    None,
                    Self::failure(*kind, display_root),
                )),
            });
        }

        for (path, node) in self.children(resolved_root, display_root) {
            let is_directory = matches!(node, SearchNode::Directory);
            items.push(PendingItem {
                listed_directory: display_root.to_path_buf(),
                item: Ok(TraversedEntry::new(path.clone(), child_depth, is_directory)),
            });
            if is_directory && traversal_depth == TraversalDepth::Recursive {
                // Nested links are enumerated but never descended into, so a
                // traversal cannot widen its scope through one. A directory below
                // an already-followed root still resolves, which is why the
                // descent takes the resolved path and the display path separately.
                let resolved_child = self
                    .resolve(&path)
                    .map_or_else(|| path.clone(), |(resolved, _)| resolved);
                self.traverse_into(
                    &resolved_child,
                    &path,
                    child_depth + 1,
                    traversal_depth,
                    items,
                );
            }
        }
    }
}

impl DocumentSearchSurface for InMemorySearchSurface {
    fn inspect(&self, path: &Path) -> io::Result<InspectedKind> {
        if let Some(override_result) = self.inspection_overrides.get(path) {
            return (*override_result).map_err(|kind| Self::failure(kind, path));
        }

        match self.resolve(path) {
            Some((_, SearchNode::File)) => Ok(InspectedKind::File),
            Some((_, SearchNode::Directory)) => Ok(InspectedKind::Directory),
            Some((_, SearchNode::Other)) => Ok(InspectedKind::Other),
            // A resolved link is never itself a node; an unresolvable one reads as absent.
            _ => Err(Self::failure(io::ErrorKind::NotFound, path)),
        }
    }

    fn inspect_without_following(&self, path: &Path) -> io::Result<InspectedKind> {
        match self.nodes.get(path) {
            Some(SearchNode::File) => Ok(InspectedKind::File),
            Some(SearchNode::Directory) => Ok(InspectedKind::Directory),
            // A link is neither a file nor a directory until it is followed.
            Some(SearchNode::Link { .. }) | Some(SearchNode::Other) => Ok(InspectedKind::Other),
            None => Err(Self::failure(io::ErrorKind::NotFound, path)),
        }
    }

    fn traverse<'surface>(
        &'surface self,
        root: &Path,
        depth: TraversalDepth,
    ) -> Box<dyn DocumentSearchTraversal + 'surface> {
        Box::new(DeclaredTraversal {
            pending: self.traversal_items(root, depth).into(),
            last_directory: None,
        })
    }
}

/// A declaration source that answers from declared facts and records what it was asked.
///
/// The recording is what makes the declaration retention rule assertable: the rule
/// is that filtering acquires once and deduplication reuses what filtering retained,
/// and without a record of what was asked the reuse is invisible to a test.
pub(crate) struct DeclaredEpubDeclarations {
    declarations: BTreeMap<PathBuf, DeclaredEpub>,
    acquisitions: RefCell<Vec<PathBuf>>,
}

/// What one declared EPUB reports when its declarations are acquired.
enum DeclaredEpub {
    Readable {
        identifier: Option<String>,
        creator: Option<String>,
        title: Option<String>,
    },
    Unreadable,
}

impl DeclaredEpubDeclarations {
    /// Creates a source that reports every EPUB as unreadable.
    pub(crate) fn new() -> Self {
        Self {
            declarations: BTreeMap::new(),
            acquisitions: RefCell::new(Vec::new()),
        }
    }

    /// Declares the creator and title one EPUB reports, with no unique identifier.
    pub(crate) fn with_declarations(
        self,
        path: impl Into<PathBuf>,
        creator: Option<&str>,
        title: Option<&str>,
    ) -> Self {
        self.with_identified_declarations(path, None, creator, title)
    }

    /// Declares the unique identifier, creator and title one EPUB reports.
    pub(crate) fn with_identified_declarations(
        mut self,
        path: impl Into<PathBuf>,
        identifier: Option<&str>,
        creator: Option<&str>,
        title: Option<&str>,
    ) -> Self {
        self.declarations.insert(
            path.into(),
            DeclaredEpub::Readable {
                identifier: identifier.map(str::to_string),
                creator: creator.map(str::to_string),
                title: title.map(str::to_string),
            },
        );
        self
    }

    /// Declares one EPUB whose declarations cannot be read.
    pub(crate) fn with_unreadable(mut self, path: impl Into<PathBuf>) -> Self {
        self.declarations
            .insert(path.into(), DeclaredEpub::Unreadable);
        self
    }

    /// Returns every path this source was asked about, in the order it was asked.
    pub(crate) fn acquisitions(&self) -> Vec<PathBuf> {
        self.acquisitions.borrow().clone()
    }
}

impl EpubDeclarationSource for DeclaredEpubDeclarations {
    fn acquire(&self, path: &Path) -> Result<EpubDeclarations, EpubDeclarationError> {
        self.acquisitions.borrow_mut().push(path.to_path_buf());
        match self.declarations.get(path) {
            Some(DeclaredEpub::Readable {
                identifier,
                creator,
                title,
            }) => Ok(
                EpubDeclarations::declared(creator.as_deref(), title.as_deref())
                    .with_identifier(identifier.as_deref()),
            ),
            // An undeclared path reads as an EPUB that will not parse, which is
            // what an unreadable file on disk produces.
            _ => Err(EpubDeclarationError::unreadable()),
        }
    }
}

/// One flattened traversal item together with the directory whose listing produced it.
///
/// The producing directory is what makes `skip_current_dir` exact. A failure can
/// arrive without a path, and a predicate reading only the item's own path has
/// nothing to test such a failure against — so it would keep it, and report a
/// branch a real traversal skipped without ever opening. Every item belongs to a
/// listing whether or not it can name itself, which is the fact worth recording.
struct PendingItem {
    listed_directory: PathBuf,
    item: Result<TraversedEntry, TraversalFailure>,
}

/// One traversal of a declared tree, flattened ahead of time.
struct DeclaredTraversal {
    pending: std::collections::VecDeque<PendingItem>,
    last_directory: Option<PathBuf>,
}

impl DocumentSearchTraversal for DeclaredTraversal {
    fn next_entry(&mut self) -> Option<Result<TraversedEntry, TraversalFailure>> {
        let pending = self.pending.pop_front()?;
        self.last_directory = match &pending.item {
            Ok(entry) if entry.is_directory() => Some(entry.path().to_path_buf()),
            _ => None,
        };
        Some(pending.item)
    }

    fn skip_current_dir(&mut self) {
        let Some(directory) = self.last_directory.take() else {
            return;
        };
        // Dropping by producing directory rather than by item path drops the whole
        // abandoned branch, including the descendant listings under it.
        self.pending
            .retain(|pending| !pending.listed_directory.starts_with(&directory));
    }
}

/// Returns an unused temporary directory path for one test.
///
/// `area` names the module under test and only makes the path readable when a
/// failing test leaves its directory behind; the process id and nanosecond stamp
/// are what actually keep concurrent tests from colliding. The directory is not
/// created — callers that need it on disk create it themselves. The returned
/// guard removes it once a passing test is done with it; see [`TempTestPath`].
///
/// # `!path.exists()` is not evidence of non-emission
///
/// Because nothing here touches the filesystem, the returned path is absent the
/// moment it is handed back. Asserting that it is still absent therefore passes
/// whether the code under test rejected its input, produced nothing, failed
/// partway, or never ran at all — it is a property of this function, not of the
/// subject. Prove non-emission from the subject's own return value instead: a
/// count that stayed at zero, or an outcome that says nothing was written.
///
/// The assertion is only meaningful once something is known to have created a
/// directory here, which is why a test that writes to one subdirectory may
/// legitimately assert a sibling was never created.
pub(crate) fn temp_test_dir(area: &str, test_name: &str) -> TempTestPath {
    TempTestPath {
        path: unique_temp_path(area, test_name),
    }
}

/// Builds the unique, uncreated path both temporary-path helpers hand out.
fn unique_temp_path(area: &str, test_name: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("system clock should be after Unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "word-image-extractor-{area}-{test_name}-{}-{nanos}",
        std::process::id()
    ))
}

/// A PNG small enough to inline whose magic bytes still identify it as one.
///
/// The signature and one complete IHDR chunk, and nothing more: there is no image
/// data, so it is deliberately not decodable. Use it wherever a payload only has to
/// be recognised as a PNG; a test that needs conversion to succeed wants
/// [`valid_png`]. Byte-identical to the integration-test constant of the same name,
/// because one name meaning two fixtures is a trap for whichever test first
/// depends on the difference.
pub(crate) const MINIMAL_PNG: &[u8] = b"\x89PNG\r\n\x1A\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1F\x15\xC4\x89";

/// Encodes a 1x1 RGBA PNG that decodes, for tests whose images must convert.
pub(crate) fn valid_png() -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    image::DynamicImage::new_rgba8(1, 1)
        .write_to(&mut cursor, image::ImageFormat::Png)
        .expect("test PNG should encode");
    cursor.into_inner()
}

/// Encodes a 4x4 GIF of `frames` frames, each a different solid colour.
///
/// With one frame it is a still GIF; with two or more the Conversion policy keeps it
/// unconverted (ADR-0034). The frames differ so that no encoder can merge them.
/// Byte-identical to the integration-test helper of the same name.
///
/// # Panics
///
/// If the `image` crate's GIF encoder rejects the frames.
pub(crate) fn animated_gif(frames: u8) -> Vec<u8> {
    let mut bytes = Vec::new();
    {
        let mut encoder = image::codecs::gif::GifEncoder::new(&mut bytes);
        for index in 0..frames {
            let shade = index.wrapping_mul(80);
            let frame = image::RgbaImage::from_pixel(4, 4, image::Rgba([shade, 0, 255, 255]));
            encoder
                .encode_frame(image::Frame::new(frame))
                .expect("test GIF frame should encode");
        }
    }
    bytes
}

/// Builds an Image write policy that accepts `formats` and does nothing else.
///
/// No Conversion policy and no GIF destination: the default shape tests want when
/// they are not exercising conversion or GIF routing, so a call site names only
/// the formats it cares about.
pub(crate) fn policy_accepting(formats: impl IntoIterator<Item = ImageFormat>) -> ImageWritePolicy {
    ImageWritePolicy::new(formats.into_iter().collect(), None, None)
}

/// Builds an Image write pipeline that accepts `formats` and does nothing else.
///
/// Delegates to [`policy_accepting`] so no Conversion policy and no GIF
/// destination are configured: the shape nearly every pipeline test wants, so a
/// call site names only the formats its test is about. A test that configures
/// conversion uses [`pipeline_converting`], which still names the target and any
/// GIF destination at the call site; a test that only routes GIFs spells out both
/// constructors. Either way what is unusual about it stays visible.
pub(crate) fn pipeline_accepting(
    formats: impl IntoIterator<Item = ImageFormat>,
) -> ImageWritePipeline {
    ImageWritePipeline::new(policy_accepting(formats))
}

/// Builds an Image write pipeline with a default Conversion policy to `target`.
///
/// The Conversion policy has no quality and is not lossless, the request every
/// target accepts. `gif_output` is the policy's GIF destination, if the test routes
/// GIFs as well.
///
/// # Panics
///
/// If the default conversion request for `target` stops validating.
pub(crate) fn pipeline_converting(
    allowed_formats: impl IntoIterator<Item = ImageFormat>,
    target: ConversionTarget,
    gif_output: Option<PathBuf>,
) -> ImageWritePipeline {
    let conversion = ConversionPolicy::try_from(ConversionRequest {
        target,
        quality: None,
        lossless: false,
    })
    .expect("test conversion request should be valid");
    ImageWritePipeline::new(ImageWritePolicy::new(
        allowed_formats.into_iter().collect(),
        Some(conversion),
        gif_output,
    ))
}

/// Returns the source names of archive acquisition warnings, in their observed order.
///
/// Every other warning kind is skipped, so a test can pin which resources failed to
/// be acquired without restating each failure's detail text.
pub(crate) fn acquisition_failure_sources(warnings: &[DocumentExtractionWarning]) -> Vec<&str> {
    warnings
        .iter()
        .filter_map(|warning| match warning {
            DocumentExtractionWarning::ArchiveImageAcquisitionFailed { source_name, .. } => {
                Some(source_name.as_str())
            }
            _ => None,
        })
        .collect()
}

/// Returns the sorted file names directly inside one directory.
///
/// # Panics
///
/// If the directory or one of its entries cannot be read.
pub(crate) fn file_names_in(directory: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(directory)
        .expect("directory should be readable")
        .map(|entry| {
            entry
                .expect("directory entry should be readable")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    names.sort();
    names
}

/// Fallback-directory resolver for intake calls that must never need one.
///
/// Extraction run intake resolves the current directory only when no input was
/// named, and only once the conversion request has validated. A test that names
/// its inputs, or expects intake to fail on conversion first, passes this so that
/// consulting the resolver anyway fails the test instead of quietly reading the
/// process working directory.
///
/// # Panics
///
/// Always, when called.
pub(crate) fn no_fallback_directory() -> io::Result<PathBuf> {
    panic!(
        "a run that names its inputs, or fails intake first, must not resolve the current directory"
    )
}

/// Returns an unused temporary `.epub` file path for one test.
///
/// `area` means what it does in [`temp_test_dir`]. Used by tests that want a single
/// archive file rather than a directory to fill. The returned guard removes the file
/// once a passing test is done with it, as [`TempTestPath`] describes.
pub(crate) fn temp_epub_path(area: &str, test_name: &str) -> TempTestPath {
    // Appended rather than set with `with_extension`, which would truncate at the last
    // `.` — an `area` or `test_name` containing one would silently eat the stamp that
    // makes the path unique.
    let path = unique_temp_path(area, test_name);
    let mut file_name = path
        .file_name()
        .expect("generated temporary path should have a file name")
        .to_os_string();
    file_name.push(".epub");
    TempTestPath {
        path: path.with_file_name(file_name),
    }
}

/// Creates a directory link used to exercise the platform filesystem through selection.
#[cfg(unix)]
pub(crate) fn create_directory_link(target: &Path, link: &Path) {
    std::os::unix::fs::symlink(target, link).expect("test directory symlink should be creatable");
}

/// Creates a directory link without requiring Windows symbolic-link privileges.
#[cfg(windows)]
pub(crate) fn create_directory_link(target: &Path, link: &Path) {
    if std::os::windows::fs::symlink_dir(target, link).is_ok() {
        return;
    }

    let output = std::process::Command::new("cmd")
        .args(["/c", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .expect("Windows junction command should run");
    assert!(
        output.status.success(),
        "test directory link should be creatable: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// Removes a directory link without following it into its target.
#[cfg(unix)]
pub(crate) fn remove_directory_link(link: &Path) {
    fs::remove_file(link).expect("test directory symlink should be removable");
}

/// Removes a Windows directory symlink or junction without following it.
#[cfg(windows)]
pub(crate) fn remove_directory_link(link: &Path) {
    fs::remove_dir(link).expect("test directory link should be removable");
}

/// Creates a file symlink used to preserve nested supported-file eligibility.
#[cfg(unix)]
pub(crate) fn create_file_symlink(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).expect("test file symlink should be creatable");
    true
}

/// Attempts to create a genuine Windows file symlink when the host permits it.
///
/// Returns whether the link was created, because unprivileged Windows hosts cannot
/// create one and there is no junction equivalent for files.
#[cfg(windows)]
pub(crate) fn create_file_symlink(target: &Path, link: &Path) -> bool {
    std::os::windows::fs::symlink_file(target, link).is_ok()
}

/// Removes a file symlink without removing its target.
pub(crate) fn remove_file_symlink(link: &Path) {
    fs::remove_file(link).expect("test file symlink should be removable");
}

/// A reader that serves a buffered payload and then fails partway through it.
///
/// Archive image discovery reads a source in two phases, so a source that fails
/// only in the second phase is the fixture that separates a bounded evidence read
/// from a failed acquisition. Both the discovery tests and the pipeline tests need
/// one, which is what puts it here rather than in either module.
pub(crate) struct FailAfterReader {
    cursor: Cursor<Vec<u8>>,
    fail_at: u64,
}

impl FailAfterReader {
    /// Creates a reader that reports an error after the requested byte offset.
    pub(crate) fn new(data: Vec<u8>, fail_at: u64) -> Self {
        Self {
            cursor: Cursor::new(data),
            fail_at,
        }
    }
}

impl Read for FailAfterReader {
    /// Reads through `fail_at`, then returns the injected acquisition failure.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let position = self.cursor.position();
        if position >= self.fail_at {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "injected archive resource failure",
            ));
        }

        let remaining = (self.fail_at - position) as usize;
        let read_len = buffer.len().min(remaining);
        self.cursor.read(&mut buffer[..read_len])
    }
}

/// Records whether a watched file appeared on disk, and the largest size it reached
/// there, while this reader still had bytes left to give.
///
/// A streamed file is claimed and grows while its source is still being read; a
/// buffered one does not exist on disk until the source is finished. Watching both
/// existence and size from inside the reader tells the two apart even before a
/// streamed write flushes its first chunk. The final end-of-file read is not
/// watched, because by then every byte has been handed over and both strategies
/// would show a whole file. Both the emission tests and the pipeline tests use it,
/// which is what puts it here rather than in either module.
pub(crate) struct DiskWatchingReader {
    cursor: Cursor<Vec<u8>>,
    watched: PathBuf,
    saw_output_file: bool,
    largest_seen: u64,
}

impl DiskWatchingReader {
    /// Creates a reader that watches `watched` on disk while serving `data`.
    pub(crate) fn new(data: Vec<u8>, watched: PathBuf) -> Self {
        Self {
            cursor: Cursor::new(data),
            watched,
            saw_output_file: false,
            largest_seen: 0,
        }
    }

    /// Returns whether the watched file existed on disk while unread bytes remained.
    pub(crate) fn saw_output_file(&self) -> bool {
        self.saw_output_file
    }

    /// Returns the largest byte length observed on disk while unread bytes remained.
    pub(crate) fn largest_seen(&self) -> u64 {
        self.largest_seen
    }
}

impl Read for DiskWatchingReader {
    /// Notes the watched file's existence and current size before a read that still returns bytes.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let unread = self.cursor.position() < self.cursor.get_ref().len() as u64;
        if unread && let Ok(metadata) = fs::metadata(&self.watched) {
            self.saw_output_file = true;
            self.largest_seen = self.largest_seen.max(metadata.len());
        }
        self.cursor.read(buffer)
    }
}

/// Ignores the live run timeline, for tests that assert files and semantic outcomes.
///
/// Document selection reports into the same stream as the rest of the run, so
/// this one observer also serves tests whose seam is `select_documents`.
#[derive(Default)]
pub(crate) struct SilentExtractionRunObserver;

impl ExtractionRunObserver for SilentExtractionRunObserver {
    /// Ignores live observations because the calling test asserts the returned outcome.
    fn on_observation(&mut self, _observation: ExtractionRunObservation) {}
}

/// Records every live fact observed through the production run seam.
#[derive(Default)]
pub(crate) struct RecordingRunObserver {
    pub(crate) observations: Vec<ExtractionRunObservation>,
}

impl ExtractionRunObserver for RecordingRunObserver {
    /// Records the complete ordered live Extraction run timeline.
    fn on_observation(&mut self, observation: ExtractionRunObservation) {
        self.observations.push(observation);
    }
}

/// Which part of a run one observation reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ObservationKind {
    SelectionProgress,
    SelectionDiagnostic,
    Extraction,
}

/// Classifies one observation for the filtered views below.
///
/// The match is exhaustive on purpose: a new observation variant fails to
/// compile here rather than being silently dropped from every filtered view,
/// which would quietly weaken the `is_empty` assertions that use them.
fn observation_kind(observation: &ExtractionRunObservation) -> ObservationKind {
    match observation {
        ExtractionRunObservation::DiscoveringDocuments { .. }
        | ExtractionRunObservation::DocumentDiscoveryFinished { .. }
        | ExtractionRunObservation::FilteringEpubs { .. }
        | ExtractionRunObservation::EpubFilteringFinished { .. }
        | ExtractionRunObservation::DeduplicatingEpubs { .. }
        | ExtractionRunObservation::EpubDeduplicationFinished { .. } => {
            ObservationKind::SelectionProgress
        }
        ExtractionRunObservation::MissingInput { .. }
        | ExtractionRunObservation::UnsupportedInput { .. }
        | ExtractionRunObservation::SkippedNonEpubInput { .. }
        | ExtractionRunObservation::SkippedDuplicateEpub { .. }
        | ExtractionRunObservation::DocumentDiscoveryFailed { .. }
        | ExtractionRunObservation::UnreadableEpubDeclarations { .. } => {
            ObservationKind::SelectionDiagnostic
        }
        ExtractionRunObservation::ExtractionStarted { .. }
        | ExtractionRunObservation::DocumentStarted { .. }
        | ExtractionRunObservation::DocumentWarning { .. }
        | ExtractionRunObservation::DocumentError { .. }
        | ExtractionRunObservation::DocumentFinished { .. }
        | ExtractionRunObservation::Terminal(_) => ObservationKind::Extraction,
    }
}

impl RecordingRunObserver {
    /// Returns the observations of one kind, in recorded order.
    fn of_kind(&self, kind: ObservationKind) -> Vec<ExtractionRunObservation> {
        self.observations
            .iter()
            .filter(|observation| observation_kind(observation) == kind)
            .cloned()
            .collect()
    }

    /// Returns the Document selection phase observations, in recorded order.
    ///
    /// Selection progress and selection diagnostics interleave in one stream, so
    /// tests that assert one without the other filter rather than read a second
    /// collection. Assert against `observations` when the interleaving matters.
    pub(crate) fn selection_progress(&self) -> Vec<ExtractionRunObservation> {
        self.of_kind(ObservationKind::SelectionProgress)
    }

    /// Returns the Document selection diagnostics, in recorded order.
    pub(crate) fn selection_diagnostics(&self) -> Vec<ExtractionRunObservation> {
        self.of_kind(ObservationKind::SelectionDiagnostic)
    }
}

/// Writes a ZIP archive containing the supplied entries in order, with the given options.
///
/// Entry order is preserved because several tests assert output numbering follows
/// archive order.
fn write_zip(path: &Path, options: SimpleFileOptions, entries: &[(&str, &[u8])]) {
    let file = fs::File::create(path).expect("test archive should be creatable");
    let mut zip = zip::ZipWriter::new(file);
    for (name, data) in entries {
        zip.start_file(*name, options)
            .expect("ZIP entry should start");
        zip.write_all(data)
            .expect("ZIP entry payload should be writable");
    }
    zip.finish().expect("test archive should finish");
}

/// Writes a ZIP archive containing the supplied entries in order.
pub(crate) fn write_zip_archive(path: &Path, entries: &[(&str, &[u8])]) {
    write_zip(path, SimpleFileOptions::default(), entries);
}

/// Returns options that store payloads uncompressed.
///
/// Tests that corrupt one payload by searching the archive bytes need stored entries,
/// because a deflated payload does not appear verbatim in the file.
fn stored_options() -> SimpleFileOptions {
    SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored)
}

/// Writes a DOCX fixture containing the supplied archive entries in order.
///
/// A DOCX fixture is nothing but a ZIP, so this delegates rather than adding steps. It
/// is kept as a separate name on purpose: DOCX tests read as building a document, and
/// the day a fixture needs real DOCX scaffolding this is where it goes.
pub(crate) fn write_docx(path: &Path, entries: &[(&str, &[u8])]) {
    write_zip_archive(path, entries);
}

/// Writes a DOCX whose single entry has an image extension but no matching magic bytes.
pub(crate) fn write_extension_fallback_docx(path: &Path) {
    write_docx(path, &[("word/media/image1.png", b"not actually a png")]);
}

/// The EPUB container declaration pointing at the package document every fixture writes.
const EPUB_CONTAINER_XML: &[u8] = br#"<?xml version="1.0" encoding="UTF-8"?>
<container version="1.0" xmlns="urn:oasis:names:tc:opendocument:xmlns:container">
  <rootfiles>
    <rootfile full-path="OEBPS/content.opf" media-type="application/oebps-package+xml"/>
  </rootfiles>
</container>"#;

/// The navigation document written whenever a fixture declares a navigation item.
///
/// Its body is deliberately empty, and no test asserts anything about it: navigation is
/// declared as `application/xhtml+xml` and its bytes carry no image signature, so
/// extraction never treats it as an image resource. Magic bytes outrank the declared
/// MIME, so it is the bytes that decide; a page whose root is `<html>` is not SVG
/// evidence even when it wraps inline `<svg>`. Only its presence matters, so the
/// declared manifest item resolves to a real archive entry.
const EPUB_NAV_XHTML: &[u8] = b"<html xmlns=\"http://www.w3.org/1999/xhtml\"><body/></html>";

/// Whether a package document declares a navigation item and references it from the spine.
enum EpubNavigation {
    /// The package declares `nav.xhtml` and the spine references it.
    Declared,
    /// The package declares no navigation document and its spine is empty.
    Absent,
}

/// Renders manifest item declarations from `(id, href, media type, properties)` tuples.
fn epub_manifest_items(resources: &[(&str, &str, &str, Option<&str>)]) -> String {
    resources
        .iter()
        .map(|(id, href, mime, properties)| {
            let properties = properties
                .map(|value| format!(" properties=\"{value}\""))
                .unwrap_or_default();
            format!("    <item id=\"{id}\" href=\"{href}\" media-type=\"{mime}\"{properties}/>")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// Renders one EPUB package document from its descriptive and manifest declarations.
///
/// [`EpubNavigation::Declared`] adds both the navigation manifest item and its spine
/// reference together, since a declared navigation document is only valid when the
/// spine references it.
fn epub_package(
    title: &str,
    creator: Option<&str>,
    navigation: EpubNavigation,
    manifest_items: &str,
) -> String {
    let creator = creator
        .map(|creator| format!("\n    <dc:creator>{creator}</dc:creator>"))
        .unwrap_or_default();
    let (nav_item, spine) = match navigation {
        EpubNavigation::Declared => (
            "    <item id=\"nav\" href=\"nav.xhtml\" media-type=\"application/xhtml+xml\" properties=\"nav\"/>\n",
            "<itemref idref=\"nav\"/>",
        ),
        EpubNavigation::Absent => ("", ""),
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<package version="3.0" unique-identifier="bookid" xmlns="http://www.idpf.org/2007/opf">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="bookid">test-book</dc:identifier>
    <dc:title>{title}</dc:title>{creator}
  </metadata>
  <manifest>
{nav_item}{manifest_items}
  </manifest>
  <spine>{spine}</spine>
</package>"#
    )
}

/// Writes an EPUB from one package document and the archive entries that follow it.
///
/// Every EPUB fixture in this module funnels through here, so the `mimetype` and
/// container entries are declared once and always come first — the order the format
/// requires. `options` decides compression for the whole archive.
fn write_epub_archive(
    path: &Path,
    options: SimpleFileOptions,
    package: &[u8],
    entries: &[(&str, &[u8])],
) {
    let mut all_entries: Vec<(&str, &[u8])> = vec![
        ("mimetype", b"application/epub+zip"),
        ("META-INF/container.xml", EPUB_CONTAINER_XML),
        ("OEBPS/content.opf", package),
    ];
    all_entries.extend_from_slice(entries);
    write_zip(path, options, &all_entries);
}

/// Writes an EPUB from the supplied package declarations and payload entries.
///
/// Takes the package document verbatim so that declaration-level tests can write
/// packages a higher-level builder would not produce.
pub(crate) fn write_epub_package(path: &Path, package: &[u8], resources: &[(&str, &[u8])]) {
    write_epub_archive(path, SimpleFileOptions::default(), package, resources);
}

/// Writes a navigable EPUB declaring one image resource, with its payload present.
pub(crate) fn write_epub_with_one_image(
    path: &Path,
    image_href: &str,
    image_mime: &str,
    image_data: &[u8],
) {
    let image_path = format!("OEBPS/{image_href}");
    write_navigable_epub(
        path,
        SimpleFileOptions::default(),
        "Magic Test",
        Some("Tester"),
        &[("img", image_href, image_mime, None)],
        &[(image_path.as_str(), image_data)],
    );
}

/// Writes an EPUB whose manifest declarations and ZIP payloads vary independently.
///
/// Nothing forces the two to agree, which is what lets tests build an EPUB declaring
/// a resource the archive does not contain. The package declares the title `Test` and
/// no creator.
pub(crate) fn write_epub_fixture(
    path: &Path,
    manifest_resources: &[(&str, &str, &str, Option<&str>)],
    archive_resources: &[(&str, &[u8])],
) {
    write_navigable_epub(
        path,
        SimpleFileOptions::default(),
        "Test",
        None,
        manifest_resources,
        archive_resources,
    );
}

/// Writes [`write_epub_fixture`]'s shape with uncompressed payloads and named declarations.
///
/// Two things differ from [`write_epub_fixture`], and tests depend on both: payloads are
/// stored rather than deflated, so a test can locate and corrupt one inside the archive
/// bytes; and the package declares the title `Magic Test` and creator `Tester`, which is
/// what the resulting output file names are built from.
pub(crate) fn write_stored_epub_fixture(
    path: &Path,
    manifest_resources: &[(&str, &str, &str, Option<&str>)],
    archive_resources: &[(&str, &[u8])],
) {
    write_navigable_epub(
        path,
        stored_options(),
        "Magic Test",
        Some("Tester"),
        manifest_resources,
        archive_resources,
    );
}

/// Corrupts one uniquely identifiable stored payload without changing ZIP metadata.
///
/// Flips the payload's first byte, so its CRC check fails. Only payload bytes change,
/// so the entry still opens and the failure surfaces when the payload is read, which
/// is the acquisition failure a cover attempt retries on. Callers keep corrupted
/// payloads shorter than Archive image discovery's evidence prefix, so the read that
/// fails is the first one, before any format is identified, whichever byte is flipped.
///
/// # Panics
///
/// If `payload` does not occur exactly once in the archive at `path`.
pub(crate) fn corrupt_stored_payload(path: &Path, payload: &[u8]) {
    let mut archive_bytes = fs::read(path).expect("test EPUB should be readable");
    let payload_start = archive_bytes
        .windows(payload.len())
        .position(|window| window == payload)
        .expect("stored test payload should occur in the EPUB");
    assert_eq!(
        archive_bytes
            .windows(payload.len())
            .filter(|window| *window == payload)
            .count(),
        1,
        "test payload must uniquely identify one archive entry"
    );
    archive_bytes[payload_start] ^= 0xff;
    fs::write(path, archive_bytes).expect("corrupted test EPUB should be writable");
}

/// Writes an EPUB that declares a navigation document alongside its resources.
fn write_navigable_epub(
    path: &Path,
    options: SimpleFileOptions,
    title: &str,
    creator: Option<&str>,
    manifest_resources: &[(&str, &str, &str, Option<&str>)],
    archive_resources: &[(&str, &[u8])],
) {
    let package = epub_package(
        title,
        creator,
        EpubNavigation::Declared,
        &epub_manifest_items(manifest_resources),
    );
    let mut entries: Vec<(&str, &[u8])> = vec![("OEBPS/nav.xhtml", EPUB_NAV_XHTML)];
    entries.extend_from_slice(archive_resources);
    write_epub_archive(path, options, package.as_bytes(), &entries);
}

/// Writes an EPUB declaring one JPEG image, with an optional manifest property.
pub(crate) fn write_epub_image(
    path: &Path,
    image_href: &str,
    properties: Option<&str>,
    data: &[u8],
) {
    let archive_path = format!("OEBPS/{image_href}");
    write_epub_with_resources(
        path,
        image_href,
        properties,
        &[(archive_path.as_str(), data)],
    );
}

/// Writes an EPUB declaring one JPEG image whose available payloads are chosen freely.
pub(crate) fn write_epub_with_resources(
    path: &Path,
    image_href: &str,
    properties: Option<&str>,
    archive_resources: &[(&str, &[u8])],
) {
    write_epub_fixture(
        path,
        &[("image", image_href, "image/jpeg", properties)],
        archive_resources,
    );
}

/// Writes an EPUB with declaration-derived identity and at most one image.
///
/// The image tuple is `(file name, payload, is cover)`; the file is declared under
/// `images/` and stored at `OEBPS/images/`. The archive declares no navigation
/// document, so it exercises the sparser package shape.
pub(crate) fn write_epub_document(
    path: &Path,
    creator: &str,
    title: &str,
    image: Option<(&str, &[u8], bool)>,
) {
    let href = image.map(|(name, _, _)| format!("images/{name}"));
    let manifest = match (&href, image) {
        (Some(href), Some((_, _, is_cover))) => epub_manifest_items(&[(
            "image",
            href.as_str(),
            "image/jpeg",
            is_cover.then_some("cover-image"),
        )]),
        _ => String::new(),
    };
    let package = epub_package(title, Some(creator), EpubNavigation::Absent, &manifest);
    let image_path = href.as_ref().map(|href| format!("OEBPS/{href}"));
    let entries: Vec<(&str, &[u8])> = match (&image_path, image) {
        (Some(image_path), Some((_, data, _))) => vec![(image_path.as_str(), data)],
        _ => Vec::new(),
    };
    write_epub_archive(
        path,
        SimpleFileOptions::default(),
        package.as_bytes(),
        &entries,
    );
}

/// Writes an EPUB with descriptive declarations and one declared cover resource.
pub(crate) fn write_epub_with_cover(path: &Path) {
    write_epub_package(
        path,
        br#"<?xml version="1.0" encoding="UTF-8"?>
<package version="3.0" unique-identifier="bookid" xmlns="http://www.idpf.org/2007/opf">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="bookid">declarations-test</dc:identifier>
    <dc:title>Retained Title</dc:title>
    <dc:creator>Retained Creator</dc:creator>
  </metadata>
  <manifest>
    <item id="cover" href="cover.png" media-type="image/png" properties="cover-image"/>
  </manifest>
  <spine></spine>
</package>"#,
        &[("OEBPS/cover.png", b"cover payload")],
    );
}

/// Writes a readable EPUB with no descriptive, cover, or resource declarations.
pub(crate) fn write_sparse_epub(path: &Path) {
    write_epub_package(
        path,
        br#"<?xml version="1.0" encoding="UTF-8"?>
<package version="3.0" unique-identifier="bookid" xmlns="http://www.idpf.org/2007/opf">
  <metadata xmlns:dc="http://purl.org/dc/elements/1.1/">
    <dc:identifier id="bookid">sparse-test</dc:identifier>
  </metadata>
  <manifest></manifest>
  <spine></spine>
</package>"#,
        &[],
    );
}

/// Opening delimiters and quotes that may precede a CLI flag or its value in prose.
///
/// Sentence punctuation (`.`, `,`, `;`, `:`, `!`, `?`), hyphens (`-`), and underscores
/// (`_`) are excluded so prefixed values such as `--convert .png`, `--formats=,png`, or
/// tokens such as `..--cover-only` and `---cover-only` are not silently trimmed into valid
/// tokens.
const CLI_FLAG_LEADING_PUNCTUATION: &[char] = &['(', '[', '{', '<', '"', '\'', '`'];

/// Closing delimiters, quotes, and sentence punctuation that may follow a CLI flag or its
/// value in prose.
///
/// Hyphens (`-`) and underscores (`_`) are excluded so malformed spellings such as
/// `--cover_only` or `--cover-only-` are rejected rather than silently trimmed.
const CLI_FLAG_TRAILING_PUNCTUATION: &[char] = &[
    ')', ']', '}', '>', '"', '\'', '`', ',', '.', ';', ':', '!', '?',
];

/// Strips leading opening wrappers and trailing closing/sentence punctuation from one token.
fn trim_cli_token(token: &str) -> &str {
    token
        .trim_start_matches(CLI_FLAG_LEADING_PUNCTUATION)
        .trim_end_matches(CLI_FLAG_TRAILING_PUNCTUATION)
}

/// Verifies `--<long>` CLI flag references in user-facing text against [`Args::command`].
///
/// Scans whitespace-separated tokens after stripping surrounding prose punctuation.
/// Every matched `--<long>` flag must be defined on [`Args`], and whenever a matched
/// flag takes values from a closed set of possible values (such as `--convert` or
/// `--formats`), its value token must match one of the accepted values.
pub(crate) struct CliFlagVerifier {
    command: clap::Command,
}

impl CliFlagVerifier {
    /// Builds a verifier backed by [`Args::command`].
    pub(crate) fn for_args() -> Self {
        Self {
            command: Args::command(),
        }
    }

    /// Sweep mode: verifies every `--<long>` token in `text` and returns how many were verified.
    ///
    /// Permits text that mentions zero flags, for sweeping rendered templates where
    /// only some messages carry CLI flag hints.
    ///
    /// # Panics
    ///
    /// Panics if any `--<long>` token names a flag `Args` does not define, attaches an
    /// inline `=value` to a switch flag, attaches an empty inline `=` value to a
    /// value-taking flag, or omits or misspells the value of a flag with a closed set of
    /// possible values.
    #[track_caller]
    pub(crate) fn assert_valid_flags(&self, text: &str) -> usize {
        let words: Vec<&str> = text.split_whitespace().collect();
        let mut flags_verified = 0;

        for (index, word) in words.iter().enumerate() {
            let trimmed = trim_cli_token(word);
            let Some(after_prefix) = trimmed.strip_prefix("--") else {
                continue;
            };
            if after_prefix.is_empty() {
                continue;
            }

            let (long, inline_value) = match after_prefix.split_once('=') {
                Some((name, value)) => (name, Some(value)),
                None => (after_prefix, None),
            };

            let argument = self
                .command
                .get_arguments()
                .find(|argument| argument.get_long() == Some(long))
                .unwrap_or_else(|| panic!("{text:?} names --{long}, which Args does not define"));

            assert!(
                inline_value.is_none() || argument.get_action().takes_values(),
                "{text:?} gives --{long} a value, but Args defines it as a switch"
            );
            if let Some(inline) = inline_value {
                assert!(
                    !trim_cli_token(inline).is_empty(),
                    "{text:?} names --{long} without its value"
                );
            }

            // A switch reports `true` and `false` as its possible values without
            // taking either from the command line, so only a flag that takes a
            // value has one to check in the wording.
            let possible_values = argument.get_possible_values();
            if argument.get_action().takes_values() && !possible_values.is_empty() {
                let raw_value = inline_value.or_else(|| words.get(index + 1).copied());
                let value = raw_value
                    .map(trim_cli_token)
                    .filter(|token| !token.is_empty())
                    .unwrap_or_else(|| panic!("{text:?} names --{long} without its value"));

                let assert_possible = |candidate: &str| {
                    assert!(
                        !candidate.is_empty()
                            && possible_values
                                .iter()
                                .any(|possible| possible.matches(candidate, false)),
                        "{text:?} gives --{long} the value {value:?}, which Args does not accept"
                    );
                };

                if let Some(delimiter) = argument.get_value_delimiter() {
                    for part in value.split(delimiter) {
                        assert_possible(part);
                    }
                } else {
                    assert_possible(value);
                }
            }

            flags_verified += 1;
        }

        flags_verified
    }

    /// Non-vacuous mode: verifies every `--<long>` token in `text` and requires at least one.
    ///
    /// Use this for surfaces known to carry a CLI flag hint or option name so a
    /// scanner regression cannot pass silently by matching zero tokens.
    ///
    /// # Panics
    ///
    /// Panics under the same conditions as [`Self::assert_valid_flags`], and also
    /// panics if `text` contains no `--<long>` flag tokens.
    #[track_caller]
    pub(crate) fn assert_names_valid_flags(&self, text: &str) -> usize {
        let flags_verified = self.assert_valid_flags(text);
        assert!(flags_verified > 0, "{text:?} names no CLI flag to check");
        flags_verified
    }
}

#[cfg(test)]
mod tests;
