Http :: [].{
	HttpHeader : { name : Str, value : Str }

	HttpAuth : [Basic({ password : Str, username : Str }), NoAuth]

	HttpRequest : {
		auth : HttpAuth,
		body : List(U8),
		headers : List(HttpHeader),
		method : Str,
		url : Str,
	}

	HttpResponse : [
		NetworkError(Str),
		Response({ body : List(U8), headers : List(HttpHeader), status : U16 }),
	]
}
