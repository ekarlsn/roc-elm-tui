import http.Request
import http.Response
import InternalHttp
import Effect

## Send HTTP requests using the shared
## [`roc-lang/http`](https://github.com/roc-lang/http) `Request` and
## `Response` types. Apps must add that package to their own `app` header
## (with the same URL as the platform) to construct `Request` values and
## read `Response` values.
Http :: [].{

	## The outcome of sending a request: either the server's response, or a
	## network-level failure (DNS, connection, TLS, etc.) before any response
	## was received.
	Result : [NetworkError(Str), GotResponse(Response.Response)]

	## Build an [Effect] that sends `request` in the background. When the
	## request completes, `to_event` turns the [Result] into an event that is
	## delivered to `update` like any other event.
	send : Request.Request, (Result -> event) -> Effect.Effect(event)
	send = |request, to_event| {
		on_response = |raw_result|
			match raw_result {
				NetworkError(msg) => to_event(NetworkError(msg))
				Response(raw_response) => to_event(GotResponse(InternalHttp.from_host_response(raw_response)))
			}
		Effect.HttpSend({
			request: InternalHttp.to_host_request(request),
			on_response: Box.box(on_response),
		})
	}
}
