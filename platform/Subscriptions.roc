import ansi.ANSI
import TcpStream

Subscriptions(event) := {
	stdin : Try(Box(ANSI.Input -> event), [NotSubscribed]),
	accept_tcp_connection : Try(
		{
			host : Str,
			port : U16,
			on_connected : Box(TcpStream -> event),
			on_disconnected : Box(TcpStream -> event),
		},
		[NotSubscribed],
	),

	## Outgoing TCP connections. The host keeps one connection open per entry
	## while the entry is present in the list. Entries are identified by
	## `address` and `port` (repeated entries open separate connections).
	## Removing an entry closes its connection. If a connection fails or is
	## closed, it is re-attempted the next time subscriptions are updated while
	## the entry is still present.
	tcp_connections : List(
		{
			address : Str,
			port : U16,
			on_connected : Box(TcpStream -> event),
			on_disconnected : Box(TcpStream -> event),
		},
	),
	tcp_receive : Try(Box((TcpStream, List(U8) -> event)), [NotSubscribed]),
	timer : Try({ fire_at : U64, on_fire : Box(event) }, [NotSubscribed]),
}.{
	none : Subscriptions(_)
	none = {
		stdin: Err(NotSubscribed),
		accept_tcp_connection: Err(NotSubscribed),
		tcp_connections: [],
		tcp_receive: Err(NotSubscribed),
		timer: Err(NotSubscribed),
	}
}
