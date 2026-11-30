import http.Header
import http.Request
import http.Response

## Bridges the shared `http` package's `Request`/`Response`/`Header` types
## (used by application code) and the plain records the Rust host reads and
## writes across the platform ABI. The host never sees `Request` or
## `Response` directly.
InternalHttp :: [].{
	HostHeader : { name : Str, value : Str }

	RequestToHost : {
		method : Str,
		headers : List(HostHeader),
		url : Str,
		body : List(U8),
	}

	ResponseFromHost : { status : U16, headers : List(HostHeader), body : List(U8) }

	ResultFromHost : [NetworkError(Str), Response(ResponseFromHost)]

	to_host_request : Request.Request -> RequestToHost
	to_host_request = |request| {
		method: Request.method(request).to_str(),
		headers: to_host_headers(Request.headers(request)),
		url: Request.uri(request),
		body: Request.body(request),
	}

	from_host_response : ResponseFromHost -> Response.Response
	from_host_response = |response|
		Response.from_status(response.status)
			.with_headers(from_host_headers(response.headers))
			.with_body(response.body)

	to_host_headers : List(Header.Header) -> List(HostHeader)
	to_host_headers = |headers| headers.map(|header| { name: header.name, value: header.value })

	from_host_headers : List(HostHeader) -> List(Header.Header)
	from_host_headers = |headers| headers.map(|header| { name: header.name, value: header.value })
}
