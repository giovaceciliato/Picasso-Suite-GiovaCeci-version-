# Media Pool and exchange

On Color, **Media Pool** opens a browser in the Gallery pane; **Gallery** returns
to stills. Search, Sort, View options and the bin selector filter it. Selecting
media already on the current video timeline selects its first instance in timeline
order and moves the playhead there. Double-clicking in the Color pool does not
insert another clip. Use **Insert at Playhead** in the context menu explicitly.
Other pages retain double-click insertion. The Color clip strip scrolls horizontally.

Pool thumbnail and list views create only visible rows. Thumbnail creation is
requested only for visible tiles, and at most 512 textures are retained (least
recently used evicted first). Filtering/sorting is cached until the project
identity, revision or filters change. A visible compound thumbnail can still be
costly; this does not move all rendering to a worker.

## File-menu exchange

**File > Export > Bin...** exports the current pool view, including its selected
bin, search and sort, as a `.picbin` file. **File > Import > Bin...** imports it to
a new bin with fresh media IDs as one undoable edit. Source files are linked in
place, not embedded or copied. Generated and file-backed media are supported;
compound/multicam media require full project export. Frame rates must match;
there is no automatic retiming. Missing video/audio remains offline. Stills are
prepared on a worker: 32 MiB compressed per image, 128 MiB of prepared pixels in
total. Missing or over-limit stills remain offline. The browser cannot read disk
paths.

**File > Export > Metadata from Media Pool...** writes `.picmeta`, a versioned,
editable Picasso JSON format (not CSV or another editor's metadata format).
Edit each row's `name`, `timecode` (`HH:MM:SS:FF`, or `null`), and `bin` (an exact,
unique existing bin name, or `null` for Master). Leave `original_name`, `path`,
`format`, `version` and `fps` unchanged. The original name and path must identify
exactly one media item. Import with **File > Import > Metadata to Media Pool...**.
All rows change as one undoable edit, or none do: missing/ambiguous matches/bins,
duplicate rows and invalid values reject the whole import. Import never relinks
media, changes duration or changes timeline clip names/edits. No changes means no
undo step.

Both formats are limited to 16 MiB and 10,000 items. Native reads, parsing,
metadata matching, still preparation and probes run in the background. Results
are rejected if project identity/revision changed during the dialog or import.
The decoder's existing path guard refuses network/protocol addresses in bins.
These are Picasso exchange formats, not Resolve `.drb` or `.drfx` files.

## Menu progress

The four exchange commands bring main from 609/638 to **613/638** (96.08%).
The other 25 entries remain planned: project libraries/archive restore, Trim
Editor, detached timelines, viewer controls, compositor tools, Lightbox,
ADR/audio cache/groups, dual screen, clean feed and tutorials need separate work.
The toolbar and OpenFX editor PRs remain independent.
