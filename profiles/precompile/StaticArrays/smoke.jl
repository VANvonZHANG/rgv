using StaticArrays
a = @SMatrix [1.0 2.0; 3.0 4.0]
@assert a * (@SVector [2.0, 3.0]) == (@SVector [8.0, 18.0])
@assert ARGS == ["hello world", "--flag"]
println("verified")
