import Effect
import InternalFile

## Read files and list directories. Both operations run in the background;
## when they finish, the result is delivered to `update` as an event.
File :: [].{

	## Build an [Effect] that reads the whole file at `filename` as bytes.
	## `to_event` turns the outcome into an event; the error is a
	## human-readable message.
	read : Str, (Try(List(U8), Str) -> event) -> Effect.Effect(event)
	read = |filename, to_event| {
		on_result = |raw_result|
			match raw_result {
				ReadError(msg) => to_event(Err(msg))
				Contents(bytes) => to_event(Ok(bytes))
			}
		Effect.ReadFile({ filename: filename, on_result: Box.box(on_result) })
	}

	## Build an [Effect] that lists the entries of the directory at `path`.
	##
	## - `Shallow` lists the direct children of `path`.
	## - `Recursive` lists everything below `path` at any depth. Symlinks are
	##   listed but never followed, so a link to a directory is not descended into.
	##
	## Every entry (files, directories, symlinks, ...) is returned as `path`
	## joined with the entry's name, in sorted order. `path` itself is not included.
	list : Str, [Shallow, Recursive], (Try(List(Str), Str) -> event) -> Effect.Effect(event)
	list = |path, mode, to_event| {
		on_result = |raw_result|
			match raw_result {
				ListError(msg) => to_event(Err(msg))
				Entries(paths) => to_event(Ok(paths))
			}
		Effect.ListFiles({ path: path, mode: mode, on_result: Box.box(on_result) })
	}
}
