## TCP client example — keeps connections to several servers open at once.
## Any key sends a message to every connected server; replies are shown in the log.
## Press 1-3 to toggle a server on/off (removing it from `tcp_connections`
## closes its connection, adding it back reconnects).
app [Event, Model, application] {
	ansi: "https://github.com/lukewilliamboswell/roc-ansi/releases/download/0.13.0/JXLM47L6CzrLXB5HBfqc27VnU6CD4jMm5Mk6dgbbovL.tar.zst",
	pf: platform "../platform/main.roc",
}

import pf.TerminalSettings
import pf.Subscriptions
import pf.Effect
import pf.Terminal
import pf.TcpStream
import pf.Context
import ansi.ANSI

application = {
	init: init,
	update: update,
	view: view,
}

Server : {
	address : Str,
	port : U16,
	enabled : Bool,
	status : [Connecting, Connected(TcpStream), Off],
}

Model : {
	servers : List(Server),
	messages : List(Str),
	message_count : U64,
}

Event : [
	ServerConnected(U64, TcpStream),
	ServerDisconnected(U64, TcpStream),
	MessageReceived(TcpStream, List(U8)),
	UserInput(ANSI.Input),
]

# Servers to connect to, e.g. `roc run examples/tcp-echo-server.roc` (port 8080)
# or `ncat -lk 8081 -e /bin/cat` for a simple echo server.
initial_servers : List(Server)
initial_servers = [
	{ address: "127.0.0.1", port: 8080.U16, enabled: Bool.True, status: Connecting },
	{ address: "127.0.0.1", port: 8081.U16, enabled: Bool.True, status: Connecting },
	{ address: "127.0.0.1", port: 8082.U16, enabled: Bool.True, status: Connecting },
]

init : Dict(Str, Str), Context, List(Str) -> { m : Model, sub : Subscriptions(Event), effects : List(Effect) }
init = |_env, _ctx, _args| {
	m = {
		servers: initial_servers,
		messages: [],
		message_count: 0,
	}
	{ m, sub: get_subs(m), effects: [] }
}

update : Context, Model, Event -> { m : Model, sub : Subscriptions(Event), effects : List(Effect) }
update = |_ctx, model, event| {
	match event {
		ServerConnected(index, stream) => {
			new_model = model
				|> update_server(index, |server| { ..server, status: Connected(stream) })
				|> log("✓ Connected to ${server_name_at(model, index)}")
			{ m: new_model, sub: get_subs(new_model), effects: [] }
		}

		ServerDisconnected(index, _) => {
			# The entry is still subscribed, so the platform reconnects on the
			# next subscription update.
			new_model = model
				|> update_server(index, |server| { ..server, status: Connecting })
				|> log("✗ Disconnected from ${server_name_at(model, index)}")
			{ m: new_model, sub: get_subs(new_model), effects: [] }
		}

		MessageReceived(stream, data) => {
			from = model.servers
				.find_first(|server| is_connected_to(server, stream))
				|> Try.map_ok(server_name)
				|> Try.ok_or("unknown")
			text = Str.from_utf8_lossy(data)
			new_model = model |> log("← ${from}: ${text}")
			{ m: new_model, sub: get_subs(new_model), effects: [] }
		}

		UserInput(Ctrl(C)) => {
			{ m: model, sub: Subscriptions.none, effects: [Exit(0)] }
		}

		UserInput(Number(N1)) => toggle_server(model, 0)
		UserInput(Number(N2)) => toggle_server(model, 1)
		UserInput(Number(N3)) => toggle_server(model, 2)

		UserInput(input) => {
			streams = connected_streams(model)
			if streams.is_empty() {
				new_model = model |> log("✗ Not connected to any server")
				{ m: new_model, sub: get_subs(new_model), effects: [] }
			} else {
				new_count = model.message_count + 1
				message = "Hello ${new_count.to_str()}: ${ANSI.input_to_str(input)}"
				data = Str.to_utf8(message)
				effects = streams.map(|stream| TcpSend({ stream, data }))
				new_model = { ..model, message_count: new_count }
					|> log("→ Sent to ${streams.len().to_str()} server(s): ${message}")
				{ m: new_model, sub: get_subs(new_model), effects }
			}
		}
	}
}

toggle_server : Model, U64 -> { m : Model, sub : Subscriptions(Event), effects : List(Effect) }
toggle_server = |model, index| {
	new_model = model
		|> update_server(
			index,
			|server|
				if server.enabled {
					{ ..server, enabled: Bool.False, status: Off }
				} else {
					{ ..server, enabled: Bool.True, status: Connecting }
				},
		)
		|> log("⇄ Toggled ${server_name_at(model, index)}")
	{ m: new_model, sub: get_subs(new_model), effects: [] }
}

## One `tcp_connections` entry per enabled server. The index is captured in
## the callbacks so events can be matched back to the right server.
get_subs : Model -> Subscriptions(Event)
get_subs = |model| {
	tcp_connections = model.servers
		.map_with_index(
			|server, index|
				if server.enabled {
					[
						{
							address: server.address,
							port: server.port,
							on_connected: Box.box(|stream| ServerConnected(index, stream)),
							on_disconnected: Box.box(|stream| ServerDisconnected(index, stream)),
						},
					]
				} else {
					[]
				},
		)
		.join()

	Subscriptions.{
		stdin: Ok(Box.box(|input| UserInput(input))),
		accept_tcp_connection: Err(NotSubscribed),
		tcp_connections,
		tcp_receive: Ok(Box.box(|stream, data| MessageReceived(stream, data))),
		timer: Err(NotSubscribed),
	}
}

update_server : Model, U64, (Server -> Server) -> Model
update_server = |model, index, fn| {
	..model,
	servers: model.servers.update(index, fn) |> Try.ok_or(model.servers),
}

log : Model, Str -> Model
log = |model, message| { ..model, messages: model.messages.append(message) }

is_connected_to : Server, TcpStream -> Bool
is_connected_to = |server, stream| {
	match server.status {
		Connected(s) => s == stream
		_ => Bool.False
	}
}

connected_streams : Model -> List(TcpStream)
connected_streams = |model| {
	model.servers.join_map(
		|server|
			match server.status {
				Connected(stream) => [stream]
				_ => []
			},
	)
}

server_name : Server -> Str
server_name = |server| "${server.address}:${server.port.to_str()}"

server_name_at : Model, U64 -> Str
server_name_at = |model, index| {
	model.servers.get(index) |> Try.map_ok(server_name) |> Try.ok_or("?")
}

view : TerminalSettings, Model -> [RawMode(List(List(Terminal))), Nothing]
view = |_settings, model| {
	server_rows = model.servers.map_with_index(
		|server, index| {
			status = match server.status {
				Connecting => [Fg(Yellow), Text("⏳ Connecting..."), Reset]
				Connected(_) => [Fg(Green), Text("✓ Connected"), Reset]
				Off => [Fg(BrightBlack), Text("○ Off"), Reset]
			}
			List.concat([Text("  [${(index + 1).to_str()}] ${server_name(server)}  ")], status)
		},
	)

	message_rows = model.messages
		|> List.take_last(10)
		|> List.map(|msg| [Fg(BrightBlack), Text(msg), Reset])

	header = List.concat(
		[[Bold, Fg(Cyan), Text("TCP Client"), Reset], [Text("Servers:")]],
		server_rows,
	)

	footer = [
		[],
		[Dim, Text("Any key sends a message, 1-3 toggles a server, Ctrl+C exits"), Reset],
	]

	rows = [header, [[], [Dim, Text("Messages (last 10):"), Reset]], message_rows, footer].join()

	RawMode(rows)
}
