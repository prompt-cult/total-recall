# 运维

total-recall 不会压缩、清理、真空化或以其他方式修改 harness 会话存储。它只读取这些存储，并只写入可丢弃的列式中间产物、缓存、暂存文件和响应溢出文件。

## 回收生成的数据

要丢弃某个 harness 生成的数据，请停止使用该 harness 的 total-recall 进程，并删除该 harness 的[缓存与中间产物根目录](../configuration-CN.md#生成的文件)。下一次剖析或搜索会重建所需内容。缓存根目录被删除时，摘要缓存会丢失；源会话不受影响。

系统临时目录 `total-recall/` 下的溢出文件会被 24 小时更早的后续受限调用清除。在没有进程使用它们时，也可以手动删除。

不要为了修复 total-recall 查询而删除或重新组织 harness 的源存储。源存储的清理请使用 harness 自身的维护工具，并用 `total-recall --harness <name> list` 验证结果路径。
