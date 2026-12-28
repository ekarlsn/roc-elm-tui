platform ""
	requires {
		[Model : model, Event : event] for application : Application
	}
	exposes [
		Application,
		Context,
		Effect,
		File,
		Http,
		Subscriptions,
		TcpStream,
		Terminal,
		TerminalSettings,
	]
	packages {
		ansi: "https://github.com/lukewilliamboswell/roc-ansi/releases/download/0.13.0/JXLM47L6CzrLXB5HBfqc27VnU6CD4jMm5Mk6dgbbovL.tar.zst",
		# HTTP data types (Method, Request, Response, Header) come from the
		# shared roc-lang/http package so apps and this platform share the
		# same nominal types. Apps must declare this same package URL.
		http: "https://github.com/roc-lang/http/releases/download/1.0.0/6ZUwqYhCS8PU9Mo6MF7oV82ET2o7KYb57CLKDq4cq4sS.tar.zst",
	}
	provides { # Rust calling Roc
		"make_event_from_http_response": make_event_from_http_response,
		"make_event_from_list_files_result": make_event_from_list_files_result,
		"make_event_from_list_u8": make_event_from_list_u8,
		"make_event_from_read_file_result": make_event_from_read_file_result,

		# Helpers for making events
		"make_event_from_str": make_event_from_str,
		"make_event_from_tcp_connected": make_event_from_tcp_connected,
		"make_event_from_tcp_disconnected": make_event_from_tcp_disconnected,
		"make_event_from_tcp_receive": make_event_from_tcp_receive,

		# Main TEA functions
		"roc_init": init_for_host,
		"roc_update": update_for_host,
		"roc_view": view_for_host,
	}
	hosted { # Roc calling Rust
	}
	targets: {
		inputs_dir: "targets/",
		x64mac: { inputs: ["libhost.a", app] },
		arm64mac: { inputs: ["libhost.a", app] },

		x64musl: { inputs: ["rcrt1.o", "libhost.a", "libunwind.a", app, "libc.a"] },
		arm64musl: { inputs: ["rcrt1.o", "libhost.a", "libunwind.a", app, "libc.a"] },
	}

import TerminalSettings
import Subscriptions
import Effect
import Application
import Terminal
import TcpStream
import Context
import Http
import File
import InternalHttp
import InternalFile
import ansi.ANSI

init_for_host : List((Str, Str)), Context, List(Str) -> { m : Box(Model), sub : Subscriptions, effects : List(Effect) }
init_for_host = |env, ctx, args| {
	init_fn = application.init
	env_dict = Dict.from_list(env)
	result = init_fn(env_dict, ctx, args)
	boxed_model = Box.box(result.m)
	{ m: boxed_model, sub: result.sub, effects: result.effects }
}

update_for_host : Context, Box(Model), Box(Event) -> { m : Box(Model), sub : Subscriptions, effects : List(Effect) }
update_for_host = |ctx, boxed_model, boxed_event| {
	model = Box.unbox(boxed_model)
	event = Box.unbox(boxed_event)
	update_fn = application.update
	res = update_fn(ctx, model, event)
	{ m: Box.box(res.m), sub: res.sub, effects: res.effects }
}

view_for_host : TerminalSettings, Box(Model) -> Try(List(Str), [Nothing])
view_for_host = |settings, boxed_model| {
	model = Box.unbox(boxed_model)
	view_fn = application.view
	v = view_fn(settings, model)
	match (v) {
		RawMode(rows) => {
			Ok(
				rows
					|> List.map(
						|row|
							row
								|> List.map(|t| t.to_str())
								|> Str.join_with(""),
					),
			)
		}
		Nothing => Err(Nothing)
	}
}

make_event_from_str : Box(Str -> Event), Str -> Box(Event)
make_event_from_str = |boxed_fn, str| {
	fn = Box.unbox(boxed_fn)
	Box.box(fn(str))
}

make_event_from_list_u8 : Box(ANSI.Input -> Event), List(U8) -> Box(Event)
make_event_from_list_u8 = |boxed_fn, list_u8| {
	fn = Box.unbox(boxed_fn)
	input = ANSI.parse_raw_stdin(list_u8)
	Box.box(fn(input))
}

make_event_from_tcp_connected : Box(TcpStream -> Event), U64 -> Box(Event)
make_event_from_tcp_connected = |boxed_fn, stream_id| {
	fn = Box.unbox(boxed_fn)
	Box.box(fn(TcpStream.new(stream_id)))
}

make_event_from_tcp_disconnected : Box(TcpStream -> Event), U64 -> Box(Event)
make_event_from_tcp_disconnected = |boxed_fn, stream_id| {
	fn = Box.unbox(boxed_fn)
	Box.box(fn(TcpStream.new(stream_id)))
}

make_event_from_tcp_receive : Box((TcpStream, List(U8) -> Event)), U64, List(U8) -> Box(Event)
make_event_from_tcp_receive = |boxed_fn, stream_id, data| {
	fn = Box.unbox(boxed_fn)
	Box.box(fn(TcpStream.new(stream_id), data))
}

make_event_from_http_response : Box(InternalHttp.ResultFromHost -> Event), InternalHttp.ResultFromHost -> Box(Event)
make_event_from_http_response = |boxed_fn, response| {
	fn = Box.unbox(boxed_fn)
	Box.box(fn(response))
}

make_event_from_read_file_result : Box(InternalFile.ReadResultFromHost -> Event), InternalFile.ReadResultFromHost -> Box(Event)
make_event_from_read_file_result = |boxed_fn, result| {
	fn = Box.unbox(boxed_fn)
	Box.box(fn(result))
}

make_event_from_list_files_result : Box(InternalFile.ListResultFromHost -> Event), InternalFile.ListResultFromHost -> Box(Event)
make_event_from_list_files_result = |boxed_fn, result| {
	fn = Box.unbox(boxed_fn)
	Box.box(fn(result))
}
