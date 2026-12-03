import TcpStream
import TerminalSettings
import Subscriptions
import Effect
import Context
import Terminal

Application(event, model) := {
	# Env, Context, Arguments
	init : Dict(Str, Str), Context, List(Str) -> { m : model, sub : Subscriptions(event), effects : List(Effect(event)) },
	update : Context, model, event -> { m : model, sub : Subscriptions(event), effects : List(Effect(event)) },
	view : TerminalSettings, model -> [RawMode(List(List(Terminal))), Nothing],
}
