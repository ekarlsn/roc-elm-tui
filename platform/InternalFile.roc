## The plain result types the Rust host sends back across the platform ABI
## for the `ReadFile` and `ListFiles` effects. Apps see these as `Try`
## values through [File].
InternalFile :: [].{
	ReadResultFromHost : [ReadError(Str), Contents(List(U8))]

	ListResultFromHost : [ListError(Str), Entries(List(Str))]
}
