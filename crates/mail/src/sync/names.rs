//! What providers call their folders, for servers that do not say what each is for. In lower case, the most usual first.
//! A name that could also mean something else, such as the Outbox, is not here.

pub(super) const ARCHIVE: &[&str] = &["archive", "archives", "all mail", "archivo", "archivados", "archiv", "archivio", "archief", "arquivo", "arquivados", "архив", "archiwum", "arşiv", "归档", "存档", "封存", "保存檔", "アーカイブ", "보관함", "보관 편지함"];
pub(super) const SENT: &[&str] = &["sent", "sent items", "sent messages", "sent mail", "enviados", "elementos enviados", "correo enviado", "enviadas", "itens enviados", "mensagens enviadas", "envoyés", "éléments envoyés", "messages envoyés", "gesendet",
    "gesendete objekte", "gesendete elemente", "gesendete nachrichten", "inviata", "inviati", "posta inviata", "messaggi inviati", "verzonden", "verzonden items", "verzonden berichten", "отправленные", "wysłane", "elementy wysłane", "odeslané",
    "odeslaná pošta", "gönderilmiş öğeler", "gönderilenler", "已发送", "已发送邮件", "已发邮件", "寄件备份", "已傳送", "已傳送郵件", "寄件備份", "送信済み", "送信済みアイテム", "送信済みメール", "送信済メール", "보낸편지함", "보낸 편지함", "보낸메일함", "보낸 메일함"];
pub(super) const SPAM: &[&str] = &["spam", "junk", "junk email", "junk e-mail", "junk mail", "bulk mail", "correo no deseado", "correo basura", "lixo eletrônico", "lixo eletrónico", "courrier indésirable", "indésirables", "spamverdacht", "junk-e-mail", "unerwünscht",
    "posta indesiderata", "ongewenste e-mail", "спам", "нежелательная почта", "wiadomości-śmieci", "nevyžádaná pošta", "gereksiz", "önemsiz", "垃圾邮件", "垃圾郵件", "迷惑メール", "스팸메일함", "스팸함", "스팸 메일함", "정크 메일"];
pub(super) const TRASH: &[&str] = &["trash", "deleted items", "deleted messages", "deleted", "bin", "papelera", "papelera de reciclaje", "elementos eliminados", "lixeira", "lixo", "itens excluídos", "itens eliminados", "corbeille", "éléments supprimés", "messages supprimés",
    "papierkorb", "gelöscht", "gelöschte objekte", "gelöschte elemente", "cestino", "posta eliminata", "prullenbak", "verwijderde items", "корзина", "удаленные", "удалённые", "kosz", "elementy usunięte", "koš", "odstraněná pošta", "çöp kutusu", "silinmiş öğeler",
    "已删除", "已删除邮件", "垃圾桶", "已刪除的郵件", "刪除的郵件", "ごみ箱", "ゴミ箱", "削除済みアイテム", "휴지통", "지운편지함", "지운 편지함"];
