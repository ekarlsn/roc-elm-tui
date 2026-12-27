## File example — list directories and read files.
## `l` lists the current directory, `r` lists it recursively (symlinks are
## not followed), `f` reads `README.md`, Ctrl+C exits.
app [Event, Model, application] {
	ansi: "https://github.com/lukewilliamboswell/roc-ansi/releases/download/0.13.0/JXLM47L6CzrLXB5HBfqc27VnU6CD4jMm5Mk6dgbbovL.tar.zst",
	pf: platform "../platform/main.roc",
}

import ansi.ANSI
import pf.Context
import pf.Terminal
import pf.TerminalSettings
import pf.Subscriptions
import pf.Effect
import pf.File

application = {
	init: init,
	update: update,
	view: view,
}

Model : {
	status : Str,
	lines : List(Str),
}

Event : [
	UserTyped(ANSI.Input),
	GotListing(Try(List(Str), Str)),
	GotFile(Try(List(U8), Str)),
]

subs : Subscriptions(Event)
subs = Subscriptions.{
	stdin: Ok(Box.box(|input| UserTyped(input))),
	accept_tcp_connection: Err(NotSubscribed),
	tcp_connections: [],
	tcp_receive: Err(NotSubscribed),
	timer: Err(NotSubscribed),
}

init : Dict(Str, Str), Context, List(Str) -> { m : Model, sub : Subscriptions(Event), effects : List(Effect) }
init = |_env, _ctx, _args| {
	m: { status: "Press l, r or f", lines: [] },
	sub: subs,
	effects: [],
}

update : Context, Model, Event -> { m : Model, sub : Subscriptions(Event), effects : List(Effect) }
update = |_ctx, model, event| {
	match event {
		UserTyped(Ctrl(C)) =>
			{ m: model, sub: Subscriptions.none, effects: [Exit(0)] }

		UserTyped(Lower(L)) =>
			{ m: { ..model, status: "Listing ." }, sub: subs, effects: [File.list(".", Shallow, |r| GotListing(r))] }

		UserTyped(Lower(R)) =>
			{ m: { ..model, status: "Listing . recursively" }, sub: subs, effects: [File.list(".", Recursive, |r| GotListing(r))] }

		UserTyped(Lower(F)) =>
			{ m: { ..model, status: "Reading README.md" }, sub: subs, effects: [File.read("README.md", |r| GotFile(r))] }

		UserTyped(_) =>
			{ m: model, sub: subs, effects: [] }

		GotListing(Ok(paths)) =>
			{ m: { status: "${paths.len().to_str()} entries", lines: paths }, sub: subs, effects: [] }

		GotListing(Err(msg)) =>
			{ m: { status: "Error: ${msg}", lines: [] }, sub: subs, effects: [] }

		GotFile(Ok(bytes)) => {
			text = match Str.from_utf8(bytes) {
				Ok(s) => s
				Err(_) => "<not valid UTF-8>"
			}
			{
				m: { status: "Read ${bytes.len().to_str()} bytes", lines: text.split_on("\n") },
				sub: subs,
				effects: [],
			}
		}

		GotFile(Err(msg)) =>
			{ m: { status: "Error: ${msg}", lines: [] }, sub: subs, effects: [] }
	}
}

view : TerminalSettings, Model -> [RawMode(List(List(Terminal))), Nothing]
view = |settings, model| {
	max_lines = if (settings.height > 4) settings.height - 4 else 0
	shown = model.lines.take_first(max_lines).map(|line| [Text(line), Reset])
	RawMode(
		List.join([
			[
				[Bold, Fg(Cyan), Text("File Example"), Reset],
				[Fg(Green), Text(model.status), Reset],
				[],
			],
			shown,
			[[Dim, Text("l: list, r: list recursively, f: read README.md, Ctrl+C: exit"), Reset]],
		]),
	)
}
