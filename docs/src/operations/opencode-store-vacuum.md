# Operations

total-recall does not compact, prune, vacuum, or otherwise modify harness session
stores. It reads them and writes only disposable columnar intermediates, caches,
staging files, and response overflow files.

## Reclaim generated data

To discard generated data for a harness, stop total-recall processes using it
and delete that harness's [cache and intermediate roots](../configuration.md#generated-files). The
next profile or search recreates what it needs. Summary caches are lost when
their cache root is deleted; source sessions are unaffected.

Overflow files under the system temporary directory's `total-recall/` directory
are removed by later capped calls once they are older than 24 hours. They can
also be deleted manually when no process is using them.

Do not delete or reorganise a harness's source store to fix a total-recall
query. Use the harness's own maintenance tools for source-store cleanup, and
verify the resulting paths with `total-recall --harness <name> list`.
