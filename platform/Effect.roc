import TcpStream
import InternalHttp

Effect(event) := [
	Print(Str),

	## Write `content` to `filename`, creating the file if it does not exist.
	## `Truncate` replaces any existing content, `Append` adds to the end.
	WriteToFile({ filename : Str, content : List(U8), mode : [Append, Truncate] }),
	TcpSend({ stream : TcpStream, data : List(U8) }),

	## To create a HttpSend effect, use [Http.send]
	HttpSend({ on_response : Box(InternalHttp.ResultFromHost -> event), request : InternalHttp.RequestToHost }),
	Exit(U16),
].{
	is_eq : Effect, Effect -> Bool
	is_eq = |lhs, rhs| match (lhs, rhs) {
		(Print(s), Print(t)) => s == t
		(WriteToFile(s), WriteToFile(t)) => s == t
		(TcpSend(s), TcpSend(t)) => s == t
		(HttpSend(s), HttpSend(t)) => s.request == t.request
		(Exit(s), Exit(t)) => s == t
		_ => Bool.False
	}
}
