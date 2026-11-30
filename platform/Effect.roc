import TcpStream
import Http

Effect(event) := [
	Print(Str),
	WriteToFile({ filename : Str, content : Str }),
	TcpSend({ stream : TcpStream, data : List(U8) }),
	HttpSend({ on_response : Box(Http.HttpResponse -> event), request : Http.HttpRequest }),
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
