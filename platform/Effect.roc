import TcpStream
import InternalHttp
import InternalFile

Effect(event) := [
	Print(Str),

	## Write `content` to `filename`, creating the file if it does not exist.
	## `Truncate` replaces any existing content, `Append` adds to the end.
	WriteToFile({ filename : Str, content : List(U8), mode : [Append, Truncate] }),

	## To create a ReadFile effect, use [File.read]
	ReadFile({ filename : Str, on_result : Box(InternalFile.ReadResultFromHost -> event) }),

	## To create a ListFiles effect, use [File.list]
	ListFiles({ path : Str, mode : [Shallow, Recursive], on_result : Box(InternalFile.ListResultFromHost -> event) }),
	TcpSend({ stream : TcpStream, data : List(U8) }),

	## To create a HttpSend effect, use [Http.send]
	HttpSend({ on_response : Box(InternalHttp.ResultFromHost -> event), request : InternalHttp.RequestToHost }),
	Exit(U16),
].{
	is_eq : _
}
