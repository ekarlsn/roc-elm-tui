## HTTP example - fetch a URL and display the response
app [Model, Event, application] {
	pf: platform "../platform/main.roc",
	ansi: "https://github.com/lukewilliamboswell/roc-ansi/releases/download/0.13.0/JXLM47L6CzrLXB5HBfqc27VnU6CD4jMm5Mk6dgbbovL.tar.zst",
}

import ansi.ANSI
import pf.Context
import pf.Terminal
import pf.TerminalSettings
import pf.Subscriptions
import pf.Effect
import pf.Http

application = {
	init: init,
	update: update,
	view: view,
}

Model : {
	status : [Loading, Done(Str)],
}

Event : [
	UserTyped(ANSI.Input),
	GotResponse(Http.HttpResponse),
]

input_to_event : ANSI.Input -> Event
input_to_event = |input| UserTyped(input)

http_response_to_event : Http.HttpResponse -> Event
http_response_to_event = |response| GotResponse(response)

init : Context, List(Str) -> { m : Model, sub : Subscriptions, effects : List(Effect) }
init = |_ctx, _args| {
	m: { status: Loading },
	sub: active_subs,
	effects: [
		Effect.HttpSend({
			request: {
				url: "https://httpbin.org/get",
				method: "GET",
				headers: [],
				body: [],
				auth: NoAuth,
			},
			on_response: Box.box(http_response_to_event),
		}),
	],
}

update : Context, Model, Event -> { m : Model, sub : Subscriptions, effects : List(Effect) }
update = |_ctx, model, event| {
	match event {
		UserTyped(Ctrl(C)) => {
			m: model,
			sub: Subscriptions.none,
			effects: [Effect.Exit(0)],
		}
		UserTyped(_) => { m: model, sub: active_subs, effects: [] }
		GotResponse(response) => {
			result_str = match response {
				Response({ status, body, .. }) => {
					status_str = U16.to_str(status)
					# Take the first 200 bytes to avoid flooding the terminal
					preview_bytes = List.take_first(body, 200)
					body_str = match Str.from_utf8(preview_bytes) {
						Ok(s) => s
						Err(_) => "<non-utf8 body>"
					}
					suffix = if List.len(body) > 200 { "..." } else { "" }
					"Status: ${status_str}\n${body_str}${suffix}"
				}
				NetworkError(msg) => "Error: ${msg}"
			}
			{
				m: { status: Done(result_str) },
				sub: active_subs,
				effects: [],
			}
		}
	}
}

active_subs : Subscriptions
active_subs = Subscriptions.{
	stdin: Ok(Box.box(input_to_event)),
	accept_tcp_connection: Err(NotSubscribed),
	tcp_connect: Err(NotSubscribed),
	tcp_receive: Err(NotSubscribed),
	timer: Err(NotSubscribed),
}

view : TerminalSettings, Model -> [RawMode(List(List(Terminal))), Nothing]
view = |_settings, model| {
	content_rows = match model.status {
		Loading => [[Fg(Yellow), Text("Fetching https://httpbin.org/get ..."), Reset]]
		Done(result) => {
			result
				|> Str.split_on("\n")
				|> List.map(|line| [Text(line), Reset])
		}
	}

	header = [
		[Fg(Cyan), Text("═══ HTTP Example ═══"), Reset],
		[Text(""), Reset],
	]
	footer = [
		[Text(""), Reset],
		[Fg(BrightBlack), Text("Press Ctrl+C to exit"), Reset],
	]

	RawMode(List.join([header, content_rows, footer]))
}
