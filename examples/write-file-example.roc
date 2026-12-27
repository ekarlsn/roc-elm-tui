## WriteToFile example — logs every keypress to a file.
## `Truncate` replaces the file contents, `Append` adds to the end.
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

application = {
	init: init,
	update: update,
	view: view,
}

Model : {
	lines_written : U64,
	last_key : Str,
}

Event : [
	UserTyped(ANSI.Input),
]

log_file : Str
log_file = "keypresses.log"

subs : Subscriptions(Event)
subs = Subscriptions.{
	stdin: Ok(Box.box(|input| UserTyped(input))),
	accept_tcp_connection: Err(NotSubscribed),
	tcp_connections: [],
	tcp_receive: Err(NotSubscribed),
	timer: Err(NotSubscribed),
}

## Start the file over with a header line.
reset_log : Str -> Effect
reset_log = |reason| WriteToFile({ filename: log_file, content: Str.to_utf8("# ${reason}\n"), mode: Truncate })

init : Dict(Str, Str), Context, List(Str) -> { m : Model, sub : Subscriptions(Event), effects : List(Effect) }
init = |_env, _ctx, _args| {
	m: { lines_written: 0, last_key: "" },
	sub: subs,
	effects: [reset_log("Session started")],
}

update : Context, Model, Event -> { m : Model, sub : Subscriptions(Event), effects : List(Effect) }
update = |_ctx, model, event| {
	match event {
		UserTyped(Ctrl(C)) =>
			{ m: model, sub: Subscriptions.none, effects: [Exit(0)] }

		UserTyped(Action(Enter)) =>
			{
				m: { lines_written: 0, last_key: "" },
				sub: subs,
				effects: [reset_log("Log reset")],
			}

		UserTyped(input) => {
			key = ANSI.input_to_str(input)
			new_model = { lines_written: model.lines_written + 1, last_key: key }
			line = "${new_model.lines_written.to_str()}: ${key}\n"
			{
				m: new_model,
				sub: subs,
				effects: [WriteToFile({ filename: log_file, content: Str.to_utf8(line), mode: Append })],
			}
		}
	}
}

view : TerminalSettings, Model -> [RawMode(List(List(Terminal))), Nothing]
view = |_settings, model| {
	RawMode([
		[Bold, Fg(Cyan), Text("WriteToFile Example"), Reset],
		[],
		[Text("Writing to: "), Fg(Yellow), Text(log_file), Reset],
		[Text("Lines appended since last reset: "), Fg(Green), Text(model.lines_written.to_str()), Reset],
		[Text("Last key: "), Fg(Green), Text(model.last_key), Reset],
		[],
		[Dim, Text("Any key appends a line (Append), Enter resets the file (Truncate), Ctrl+C exits"), Reset],
	])
}
