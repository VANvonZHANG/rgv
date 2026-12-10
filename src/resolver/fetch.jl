using Pkg
using FileWatching: mkpidlock

function fetch_source(row)
    name, uuid, tree = split(row, '\t'; keepempty = false)
    hash = Base.SHA1(tree)
    uuid = Base.UUID(uuid)
    # Use the same source directory and lock as Pkg.instantiate.
    path = Pkg.Operations.find_installed(String(name), uuid, hash)
    isdir(path) && return false
    Pkg.OFFLINE_MODE[] && error("offline: source for $name ($tree) is not in the depot")
    server = Pkg.pkg_server()
    server === nothing && error("JULIA_PKG_SERVER is disabled")
    mkpath(dirname(path))
    return mkpidlock(path * ".pid"; stale_age = 10) do
        isdir(path) && return false
        url = "$server/package/$uuid/$tree"
        Pkg.Operations.install_archive([url => true], hash, path) ||
            error("could not fetch and verify $name ($tree) from $url")
        return true
    end
end

downloaded = count(identity, asyncmap(fetch_source, eachline(stdin); ntasks = 8))
println("Fetched $downloaded package source trees into the Julia depot")
