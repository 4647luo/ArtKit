use thiserror::Error;

use artkit_plugin_api::PackageError;
use artkit_storage::StorageError;

#[derive(Debug, Error)]
pub enum ManagerError {
    #[error("功能不存在：{0}")]
    NotFound(String),
    #[error("功能未安装：{0}")]
    NotInstalled(String),
    #[error("功能未启用：{0}")]
    Disabled(String),
    #[error("该功能尚未开发完成，暂不可安装")]
    Planned,
    #[error("功能依赖不满足：{0}")]
    Dependency(String),
    #[error("功能缺少所需权限：{0}")]
    Permission(String),
    #[error("功能包无效：{0}")]
    InvalidPackage(String),
    #[error("功能启动失败：{0}")]
    Spawn(String),
    #[error("功能运行异常：{0}")]
    Runtime(String),
    #[error("功能返回错误：{0}")]
    Rpc(String),
    #[error("功能响应超时（{} ms）", .0.as_millis())]
    Timeout(std::time::Duration),
    #[error("功能完整性校验失败：{0}")]
    Integrity(String),
    #[error("文件操作失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("数据库错误：{0}")]
    Db(String),
}

impl From<StorageError> for ManagerError {
    fn from(e: StorageError) -> Self {
        ManagerError::Db(e.to_string())
    }
}

impl From<PackageError> for ManagerError {
    fn from(e: PackageError) -> Self {
        ManagerError::InvalidPackage(e.to_string())
    }
}