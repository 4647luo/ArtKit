use thiserror::Error;

#[derive(Debug, Error)]
pub enum AppError {
    #[error("文件读写失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("数据解析失败：{0}")]
    Json(#[from] serde_json::Error),
    #[error("数据库错误：{0}")]
    Database(String),
    #[error("功能错误：{0}")]
    Plugin(String),
    #[error("功能未安装：{0}")]
    PluginNotInstalled(String),
    #[error("功能未启用：{0}")]
    PluginDisabled(String),
    #[error("屏幕捕获失败：{0}")]
    Capture(String),
    #[error("设置无效：{0}")]
    InvalidSettings(String),
    #[error("系统错误：{0}")]
    System(String),
    #[error("未找到：{0}")]
    NotFound(String),
    #[error("操作失败：{0}")]
    Other(String),
}

impl AppError {
    pub fn message(&self) -> String {
        self.to_string()
    }
}

impl From<AppError> for String {
    fn from(value: AppError) -> Self {
        value.to_string()
    }
}