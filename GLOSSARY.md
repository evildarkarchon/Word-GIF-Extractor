# Word Image Extractor

This context names the concepts involved in extracting images from document archives and writing them to disk.

## Language

**Extraction run**:
The project workflow for turning requested input paths into processed documents and a final outcome, including Document selection and per-document extraction.
_Avoid_: CLI orchestration, processing loop

**Extraction run request**:
The ready-to-execute handoff produced by Extraction run intake, containing the requested inputs, workflow policies, and facts needed to classify the eventual Extraction run outcome. The Extraction run consumes it exactly once; it excludes pre-run intake notices and terminal wording.
_Avoid_: Run options, prepared options, configuration bundle

**Extraction run outcome**:
The terminal result of an Extraction run, distinguishing no selected documents, no produced output, and produced output. Produced output retains its output-purpose classification and only the applicable conversion and GIF-routing facts. Whenever documents were selected, the outcome also records how many of them failed to extract, if any did; a run that selected no documents had none to fail. Every outcome, including one that selected no documents, records how many requested inputs Document selection rejected, if any were. The run reported an error exactly when either count is present. The outcome excludes terminal wording and raw cross-module counters.
_Avoid_: Run report, extraction summary, final counters

**Applicable outcome facts**:
Which optional fact groups the eventual Extraction run outcome may carry — the applicable conversion and GIF-routing facts — together with the GIF destination when routing applies. An Extraction run reads it directly from Image write policy when the run begins, rather than caching it in the Extraction run request or routing it through Document extraction. It excludes counts, terminal wording, and outcome classification. Cover intent is classification input rather than an applicable fact group: whether a run sought covers reaches the Extraction run outcome at the moment that outcome is classified, never through this value.
_Avoid_: Conversion requested flag, run summary facts, presentation intent

**Extraction run observation**:
One structured, ordered fact emitted while an Extraction run progresses, spanning Document selection progress and diagnostics, per-document extraction status, and the terminal Extraction run outcome. It is the run's single observation vocabulary: every emitter reports through it, so no part of the run transports facts belonging to a second one. It excludes terminal wording, user-interface commands, and run policy.
_Avoid_: Run event, progress callback, UI command

**Extraction run presentation**:
The project responsibility for turning Extraction run observations into terminal output, including progress display, diagnostic and warning rendering, defaulted-input notice, and the terminal summary. It owns run-time terminal wording and excludes CLI option parsing, CLI option-validation wording, outcome classification, and observation ordering.
_Avoid_: Terminal adapter, observer, renderer, UI

**Document extraction**:
The per-document responsibility within an Extraction run for turning one selected document into an extraction outcome, including document-kind handling, cover behavior, warnings, and output classification. It excludes Document selection, cross-document sequencing, and run-level presentation.
_Avoid_: Per-document execution, document processor

**Document extraction outcome**:
The terminal result of Document extraction: either completed or failed with a document-local error, while retaining any image-write facts produced before completion or failure. A failed outcome does not end the Extraction run or imply that no files were emitted.
_Avoid_: Per-file result, extraction return value

**Document extraction facts**:
The opaque facts produced by the Image write pipeline and retained unchanged by a Document extraction outcome: the document's Emitted image tally and its ordered Document extraction warnings. What the document's output was for — covers only, included normal images, or nothing emitted — is read off its tally rather than carried beside it; an Extraction run folds each document's Emitted image tally directly into its Extraction run outcome, so folding several documents cannot produce inconsistent totals or a classification that disagrees with them.
_Avoid_: Image write result, extraction summary, raw counters

**Document extraction warning**:
A structured, non-fatal, user-observable fact produced during Document extraction by the Image write pipeline for an archive resource or image. It excludes terminal wording, which belongs to Extraction run presentation.
_Avoid_: Image write warning, warning string

**Document extraction error**:
The document-local failure attached to a failed Document extraction outcome. It preserves its underlying cause without exposing document-adapter or Image write pipeline error types across the Document extraction seam.
_Avoid_: Image write failure, raw anyhow error

**EPUB cover policy**:
The per-run choice to extract a required EPUB cover instead of normal document images, and whether an EPUB without a usable cover falls back to normal images. A usable cover is a cover file that was written; a cover candidate whose Image format was filtered out, whose payload could not be read, or that is missing is not one. Its absence is what asks for normal images, so a run seeking no covers carries no cover policy at all and cover behaviour reaches only the document kind that has covers. It excludes Image formats, conversion, GIF routing, and Image file emission choices, which belong to Image write policy.
_Avoid_: Document extraction policy, cover flags, extraction booleans

**Document selection**:
The part of an Extraction run that decides which discovered documents are eligible to process and what document-level facts are known before extraction, including EPUB filtering, duplicate handling, Document identity, and per-document Output placement. A run may restrict eligibility to EPUB documents alone; selection is told that eligibility is restricted, never why, and reports each document it skips for that reason as a Document selection diagnostic. A non-empty EPUB filter restricts eligibility the same way, because no other document kind can match one; that reason is selection's own, so it decides it from the filter rather than being told. A path discovery found more than once is one document, named by the user if any of its sightings was; recognizing two different files as the same book is a separate rule, decided by Document identity together with the package's unique identifier. Each EPUB skipped as a duplicate is reported as a Document selection diagnostic naming the EPUB it duplicates, and a run may keep every duplicate instead. A selected document's Document identity is stable across EPUB cover policies.
_Avoid_: File collection, scan results, work item builder

**Document discovery**:
The part of Document selection that inspects requested files and directories through the Document search surface, reports non-fatal inspection failures, and yields supported document candidates in encounter order. Each candidate carries how it was found — named by the user, or turned up by a directory search — because discovery is the last stage that still knows: the same file named directly and reached through a directory above it yields two candidates that are equal as paths, which Document selection, not discovery, makes one. It excludes EPUB filtering, deduplication, Document identity, and Output placement.
_Avoid_: File collection, directory scan, input traversal, source discovery

**Document search surface**:
What Document discovery can observe about the world it searches — what one path is, with and without following links; what one directory directly contains; and what a recursive traversal of one directory yields, in encounter order. The filesystem surface lists and traverses each directory in file-name order, ignoring case, so encounter order does not depend on the operating system. Every observation may instead report a failure, and a failure to observe a genuinely absent path is distinguishable from every other failure. A traversal failure knows its position in the traversal even when it does not know the path it belongs to. It excludes document-kind classification, EPUB declarations, and archive payload reads.
_Avoid_: Filesystem, file system adapter, VFS, path provider

**Selected document**:
The immutable handoff produced by Document selection for one eligible document, containing its source identity, document kind, Output placement, the display name its Document identity decides, and any retained EPUB declarations. Its document kind is authoritative, Document extraction consumes it exactly once, and later declaration acquisition cannot revise its identity or placement.
_Avoid_: Extraction work item, selected file, document task

**Office document**:
A ZIP-packaged Office Open XML or OpenDocument file — a word-processing document, presentation, spreadsheet or drawing, or a template of one — that Document selection recognizes by its extension. Its document images are the entries in its Office package's media folder and nothing else: a preview thumbnail, markup, or an embedded object elsewhere in the archive is not a document image, and is neither extracted nor warned about. Legacy binary and flat-XML office files are not Office documents.
_Avoid_: DOCX (for every Office document), Word document, ZIP document

**Office package**:
The packaging convention one Office document follows, decided by its extension: which suite laid out the archive, and so which media folder holds its document images. Macro-enabled, template and show variants of a format share its Office package.
_Avoid_: Office format, archive layout, suite

**Source identity**:
The path a Selected document was found at, fixed by Document selection and unchanged by anything Document extraction later learns. It is distinct from Output placement even when Output placement is derived from it.
_Avoid_: Input path, file path, source file

**Output placement**:
Where one Selected document's images are written: its output directory and the output base name its Document identity decided. Document selection fixes it when it selects the document, before extraction begins, and it travels whole to the Image write pipeline; nothing downstream revises it. Deriving the directory from the Source identity does not make them one fact. It excludes collision handling and per-image naming, which belong to Image file emission.
_Avoid_: Output target, output location, destination pair, output dir, output path

**Document identity**:
The identity Document selection assigns one document, from which its output base name, display name, and EPUB filter match are all decided, and from which, together with the package's unique identifier, its duplicate recognition is decided. Two EPUBs are the same book when they declare the same identifier, creator and title; an EPUB with no identifier counts only when it declares both a creator and a title, and an EPUB that declares neither is never a duplicate, whatever its file name. It is declared when the document's EPUB declarations carry a non-blank creator or title, and otherwise comes from the document's path; a blank declaration counts as no declaration, and a declared identity never equals a path identity. It decides the base name an Output placement carries but not the output directory, and it excludes the Archive resource identity of anything inside the document.
_Avoid_: Declared identity, display identity, metadata identity

**Document selection progress**:
The live, user-observable status of Document selection while it discovers documents, filters EPUBs, and removes duplicates. Each phase reports a running status and exactly one finished status, both as Extraction run observations. Discovery has no denominator until it has finished finding, so it reports only a growing count, while filtering and deduplication run against a known candidate set every member of which must be accounted for before their finished status is meaningful. It excludes per-document extraction status and terminal presentation details.
_Avoid_: Run events, selection UI events, progress callbacks

**Document selection diagnostic**:
A non-fatal fact explaining why Document selection skipped a requested input or a duplicate EPUB, could not inspect part of its document search, or could not use document metadata. Non-fatal means selection continues with everything else; it does not mean the run succeeds. A requested input that does not exist, or that is neither a directory nor a file of a supported document kind, is rejected: its diagnostic is an error, and the Extraction run outcome counts it. Only an input the user named is rejected; an unsupported file a directory search turns up is not a document and is passed over without a diagnostic. It excludes per-document extraction warnings and terminal wording.
_Avoid_: Warning string, selection error, progress message

**Extraction run intake**:
The project policy for parsing user options, validating option combinations with CLI-facing error wording, and turning valid options into one ready-to-run Extraction run request (plus any defaulted-input path), including input fallback, image format selection, GIF-only behavior, conversion defaults, and EPUB filters.
_Avoid_: Argument normalization, options builder

**Image write pipeline**:
The project policy for turning archive image sources into files on disk, including Archive image discovery, output naming, conversion outcomes, Document extraction warnings, the Emitted image tally, and special GIF routing. A conversion that cannot produce the requested bytes falls back the same way whatever the Image write purpose: the original bytes are emitted under their original Image format, as a conversion-skipped image.
_Avoid_: Save helper, output utility

**Image file emission**:
The responsibility within the Image write pipeline for naming, placing and completing every image one pipeline invocation emits under an Output placement: whether names are singular or numbered, each image's ordinal across every image it emits including routed GIFs, the directory its Emitted image role sends it to, and a collision-free name claimed without overwriting existing output, fitted to what the filesystem can create. It excludes Archive image discovery, conversion, the Image write purpose, and extraction counts.
_Avoid_: Atomic image emission, output writer, naming helper

**Image write policy**:
The valid per-run choices that govern how the Image write pipeline accepts and emits images, including requested Image formats, an optional Conversion policy, GIF destination, and the Image size limit.
_Avoid_: Extraction config, writer options

**Image size limit**:
The per-run ceiling on how many bytes one archive image source may hold, 256 MiB unless the run sets another. It is checked against the bytes actually read, never against the size an archive declares. A source that runs past it is a Document extraction warning and writes nothing, and a required EPUB cover that runs past it writes no cover, so EPUB cover extraction moves on to the next candidate. It bounds the payload read, not what conversion decodes from it.
_Avoid_: Max entry size, size cap, file size limit

**Image write purpose**:
The role an archive image source is created with in the Image write pipeline: a normal image or a required EPUB cover. Every source in one set shares it. Apart from deciding which side of the Emitted image tally an image is entered under, it changes behaviour only in Archive image discovery — what an unidentified Image format means, and whether a filtered one warns — and never conversion or Image file emission.
_Avoid_: Write mode, archive image purpose, extraction kind

**Emitted image role**:
The closed four-way role one image takes as the Image write pipeline emits it: GIF-routed, converted, conversion-skipped, or preserved. Exactly one role applies to each emitted image, which is what keeps the converted, conversion-skipped and GIF-routed counts from together exceeding the emitted count. A GIF-routed role carries the destination that routing sends it to, so a routed image and its destination cannot be decided apart. Preserved covers both an unrequested conversion and a conversion that kept a matching source, because neither is counted and the applicable warning fact carries the difference. Each emitted image's role is recorded once into the Emitted image tally. It excludes Image write purpose, output naming, and the tally it is recorded into.
_Avoid_: Conversion flags, emission booleans, write mode

**Emitted image tally**:
The record of emitted images in which every image is entered exactly once, under its Image write purpose and its Emitted image role. Tallies combine by addition — across one document's attempts and across an Extraction run's documents — so at every level the converted, conversion-skipped and GIF-routed totals never together exceed the emitted total, and whether output was covers only, included normal images, or nothing is read off the tally rather than recorded beside it.
_Avoid_: Image write counts, emitted-image totals, output purpose, counters

**EPUB cover extraction**:
The EPUB-only responsibility for identifying and ordering cover candidates, handing over from each one that writes no cover to the next, avoiding repeated attempts at the same Archive resource identity, and, when no candidate writes a usable cover, optionally falling back to normal images. A usable cover is a cover file that was written, so the first one written ends the search, and an EPUB falls back exactly when none was. It excludes EPUB declaration acquisition, archive resource reading mechanics, and Image file emission.
_Avoid_: Cover pipeline, cover selection, cover helper

**Cover candidate**:
One declared manifest resource considered for cover use by EPUB cover extraction, carrying the declared facts that ordering and exclusion are decided from. Several distinct cover candidates can share a single Archive resource identity, so a candidate is a reference under consideration rather than the payload it resolves to. It excludes archive payload acquisition and Image write decisions.
_Avoid_: Cover match, cover entry, candidate path

**Archive image discovery**:
The per-resource policy within the Image write pipeline for acquiring archive sources and deciding which may be emitted, including Image format identification, requested format filtering, enforcing the Image size limit on every payload it hands on, whether that payload is buffered or streamed to its file, and non-fatal acquisition, size-limit or fallback warning facts.
_Avoid_: Candidate normalization, resource filter

**Archive resource identity**:
The stable identity of one archive payload across multiple document references within a single EPUB resource archive, used to recognize repeated attempts and exclusions without treating reference spelling as payload identity. It has no equality meaning across different archives or archive sessions. References that cannot be resolved to a payload remain distinct.
_Avoid_: ZIP index, resource path

**EPUB resource archive**:
The ordered custody of resources declared by an EPUB together with their available archive payloads. It owns deterministic ordering, the distinction between document-facing references and Archive resource identity, and scoped payload acquisition. It resolves each declared reference against the archive root once, and a reference that climbs above that root is an unavailable resource. Failure to establish that custody fails Document extraction, while the unavailability of one declared resource is a non-fatal acquisition fact. It excludes cover-candidate ordering, retry or completion decisions, fallback behavior, Archive image discovery, and Image file emission.
_Avoid_: Direct ZIP adapter, resource list

**EPUB declarations**:
The payload-free facts declared by an EPUB and retained across Document selection and Document extraction, including descriptive metadata, cover identity, and resource declarations. Once retained, they are the authoritative declaration facts for that Extraction run. They exclude archive payload acquisition and Archive resource identity resolution.
_Avoid_: EPUB metadata, manifest snapshot, EPUB document model

**Image format**:
The project-normalized identity of image bytes used to decide whether an image is extractable, writable, and convertible, independent of how a document labels it.
_Avoid_: Raw extension, MIME type, detected kind

**Conversion policy**:
The valid target encoding requested for extracted images, including only the settings meaningful to that target and whether matching source bytes should be preserved. An image it cannot convert, a required EPUB cover included, is emitted in its original bytes, so its fallback does not depend on the Image write purpose. An animated GIF is one it will not convert, because every target holds a single frame; whether a GIF is animated is decided from its bytes, after every format-only decision. It excludes GIF routing.
_Avoid_: Conversion flags, conversion options
