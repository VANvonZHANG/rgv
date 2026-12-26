using Libdl
using PythonCall

prefix = realpath(ENV["CONDA_PREFIX"])
@assert realpath(Sys.BINDIR) == joinpath(prefix, "bin")
@assert Base.active_project() == joinpath(@__DIR__, "Project.toml")
@assert ENV["JULIA_CONDAPKG_BACKEND"] == "Null"

numpy = pyimport("numpy")
python = realpath(pyconvert(String, pyimport("sys").executable))
library = realpath(Libdl.dlpath(PythonCall.python_library_handle()))
module_file = realpath(pyconvert(String, numpy.__file__))
println("Julia ", VERSION, " at ", Sys.BINDIR)
println("Project ", Base.active_project())
println("Depot ", realpath(first(DEPOT_PATH)))
println("sys.executable ", python)
println("libpython ", library)
println("NumPy ", module_file)

@assert python == realpath(ENV["JULIA_PYTHONCALL_EXE"]) == realpath(joinpath(prefix, "bin", "python"))
@assert dirname(python) == joinpath(prefix, "bin")
@assert dirname(library) == joinpath(prefix, "lib")
@assert startswith(module_file, joinpath(prefix, "lib", ""))

result = pyconvert(Int, numpy.dot((1, 2, 3), (4, 5, 6)))
@assert result == 32
println("NumPy dot product = ", result)
