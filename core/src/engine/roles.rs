//! What each folder on a server is for. Servers that say so are believed; for the others the names decide, in the
//! languages mail programs create them in.

use crate::imap::{Listed, utf7};
use crate::model::Role;
use crate::store::{Found, fold};

/// Folded names, the more certain first.
const NAMES: [(Role, &str); 5] = [
    (
        Role::Sent,
        "sent|sent items|sent messages|sent mail|sent-mail|outbox sent|wyslane|elementy wyslane|wiadomosci wyslane|poczta wyslana|gesendet|gesendete objekte|gesendete elemente|gesendete|envoyes|elements envoyes|messages envoyes|\
         enviados|elementos enviados|mensajes enviados|enviadas|itens enviados|inviati|inviata|posta inviata|verzonden|verzonden items|verzonden berichten|skickat|skickade|sendt|sendte elementer|sendt post|lahetetyt|odeslane|odeslana posta|odoslane|elkuldott|trimise|надіслані|отправленные",
    ),
    (
        Role::Drafts,
        "drafts|draft|szkice|kopie robocze|wersje robocze|robocze|entwurfe|entwurf|brouillons|borradores|bozze|concepten|concept|rascunhos|utkast|kladder|luonnokset|koncepty|rozepsane|rozpisane|piszkozatok|ciorne|чернетки|черновики",
    ),
    (
        Role::Trash,
        "trash|deleted|deleted items|deleted messages|bin|kosz|elementy usuniete|usuniete|papierkorb|geloschte objekte|geloschte elemente|geloscht|corbeille|elements supprimes|papelera|elementos eliminados|cestino|posta eliminata|prullenbak|\
         verwijderde items|lixeira|itens excluidos|papperskorgen|papirkurv|slettet post|roskakori|kos|smazana posta|lomtar|cos de gunoi|кошик|корзина|удаленные",
    ),
    (
        Role::Junk,
        "junk|spam|junk e-mail|junk email|junk mail|bulk mail|bulk|wiadomosci-smieci|wiadomosci smieci|niechciane|smieci|spamverdacht|spam-verdacht|unerwunscht|courrier indesirable|pourriel|indesirables|correo no deseado|posta indesiderata|\
         ongewenste e-mail|ongewenste mail|lixo eletronico|lixo|skrappost|soppelpost|uonsket e-mail|roskaposti|nevyzadana posta|levelszemet|спам",
    ),
    (Role::Archive, "archive|archives|archiwum|archiv|archivio|archivo|archief|arquivo|arkiv|arkisto|архів|архив"),
];

/// The server's list as the store keeps it. Every role goes to one folder at most, except Gmail's views.
pub(super) fn found(listed: &[Listed]) -> Vec<Found> {
    let mut found: Vec<Found> = listed
        .iter()
        .map(|folder| Found { path: folder.path.clone(), delimiter: folder.delimiter, role: said(folder), selectable: !folder.has("\\Noselect") && !folder.has("\\NonExistent") })
        // Only the name over Gmail's own folders, none of which is shown under it.
        .filter(|folder| folder.selectable || !matches!(folder.path.as_str(), "[Gmail]" | "[Google Mail]"))
        .collect();
    if !found.iter().any(|folder| folder.role == Some(Role::Inbox)) {
        found.insert(0, Found { path: "INBOX".into(), delimiter: found.first().and_then(|folder| folder.delimiter), role: Some(Role::Inbox), selectable: true });
    }
    // Two folders of one kind: the first has it, as a second Sent is one some other program made.
    let mut taken = Vec::new();
    for folder in &mut found {
        if let Some(role) = folder.role.filter(|role| *role != Role::View) {
            if taken.contains(&role) || !folder.selectable {
                folder.role = None;
            } else {
                taken.push(role);
            }
        }
    }
    // Gmail names no archive: there it is All Mail.
    for (role, names) in NAMES.iter().filter(|(role, _)| !taken.contains(role) && !(*role == Role::Archive && taken.contains(&Role::All))).collect::<Vec<_>>() {
        let own: Vec<Option<String>> = found.iter().map(|folder| top_name(folder).filter(|_| folder.role.is_none() && folder.selectable)).collect();
        let best = names.split('|').find_map(|name| own.iter().position(|own| own.as_deref() == Some(name.trim())));
        if let Some(best) = best {
            found[best].role = Some(*role);
        }
    }
    found
}

/// The user's own choice of folders goes over what the server and the names say.
pub(super) fn prefer(found: &mut [Found], chosen: &[(Role, String)]) {
    for (role, path) in chosen {
        let Some(at) = found.iter().position(|folder| folder.path == *path && folder.selectable && folder.role != Some(Role::Inbox)) else { continue };
        for folder in found.iter_mut().filter(|folder| folder.role == Some(*role)) {
            folder.role = None;
        }
        found[at].role = Some(*role);
    }
}

fn said(folder: &Listed) -> Option<Role> {
    if folder.path.eq_ignore_ascii_case("INBOX") {
        return Some(Role::Inbox);
    }
    const ATTRIBUTES: [(&str, Role); 11] = [
        ("\\Sent", Role::Sent),
        ("\\Drafts", Role::Drafts),
        ("\\Trash", Role::Trash),
        ("\\Junk", Role::Junk),
        ("\\Spam", Role::Junk),
        ("\\Archive", Role::Archive),
        ("\\All", Role::All),
        ("\\AllMail", Role::All),
        ("\\Flagged", Role::View),
        ("\\Starred", Role::View),
        ("\\Important", Role::View),
    ];
    ATTRIBUTES.iter().find(|(attribute, _)| folder.has(attribute)).map(|(_, role)| *role)
}

/// The folded name of a folder at the top, which directly under INBOX counts as.
fn top_name(folder: &Found) -> Option<String> {
    let name = match folder.delimiter {
        Some(delimiter) => match folder.path.split_once(delimiter) {
            None => folder.path.as_str(),
            Some((parent, name)) if parent.eq_ignore_ascii_case("INBOX") && !name.contains(delimiter) => name,
            Some(_) => return None,
        },
        None => folder.path.as_str(),
    };
    Some(fold(&utf7::decode(name)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::prefix;

    fn listed(folders: &[(&str, &str)]) -> Vec<Listed> {
        folders.iter().map(|(path, attributes)| Listed { path: path.to_string(), delimiter: Some('/'), attributes: attributes.split_whitespace().map(str::to_string).collect() }).collect()
    }

    fn roles(folders: &[(&str, &str)]) -> Vec<(String, Option<Role>)> {
        found(&listed(folders)).into_iter().map(|folder| (folder.path, folder.role)).collect()
    }

    fn role(folders: &[(&str, &str)], path: &str) -> Option<Role> {
        roles(folders).into_iter().find(|(own, _)| own == path).unwrap().1
    }

    #[test]
    fn the_users_choice_goes_over_the_servers() {
        let mut found = found(&listed(&[("INBOX", ""), ("Sent", "\\Sent"), ("Wysłane z telefonu", ""), ("Trash", "\\Trash")]));
        prefer(&mut found, &[(Role::Sent, "Wysłane z telefonu".into()), (Role::Trash, "INBOX".into()), (Role::Junk, "gone".into())]);
        let roles: Vec<Option<Role>> = found.iter().map(|folder| folder.role).collect();
        assert_eq!(roles, [Some(Role::Inbox), None, Some(Role::Sent), Some(Role::Trash)]);
    }

    #[test]
    fn a_server_that_says_what_its_folders_are_is_believed() {
        let icloud = [("INBOX", ""), ("Archive", "\\Archive"), ("Deleted Messages", "\\Trash"), ("Drafts", "\\Drafts"), ("Junk", "\\Junk"), ("Sent Messages", "\\Sent"), ("Trash", "")];
        assert_eq!(role(&icloud, "Deleted Messages"), Some(Role::Trash));
        assert_eq!(role(&icloud, "Trash"), None);
        let gmail = [
            ("INBOX", ""),
            ("[Gmail]", "\\Noselect"),
            ("[Gmail]/Wszystkie", "\\All"),
            ("[Gmail]/Kosz", "\\Trash"),
            ("[Gmail]/Wa&AXw-ne", "\\Important"),
            ("[Gmail]/Oznaczone", "\\Flagged"),
            ("Archiwum", ""),
        ];
        assert_eq!(role(&gmail, "[Gmail]/Wszystkie"), Some(Role::All));
        assert_eq!((role(&gmail, "[Gmail]/Wa&AXw-ne"), role(&gmail, "[Gmail]/Oznaczone")), (Some(Role::View), Some(Role::View)));
        assert_eq!(role(&gmail, "Archiwum"), None, "a label of that name is a label");
        assert!(roles(&gmail).iter().all(|(path, _)| path != "[Gmail]"));
    }

    #[test]
    fn names_decide_where_the_server_says_nothing() {
        let polish = [("INBOX", ""), ("Elementy wys&AUI-ane", ""), ("Kosz", ""), ("Wersje robocze", ""), ("Wiadomo&AVs-ci-&AVs-mieci", ""), ("Archiwum", ""), ("Praca", ""), ("Praca/Archiwum", "")];
        assert_eq!(roles(&polish).into_iter().filter_map(|(_, role)| role).collect::<Vec<_>>(), [Role::Inbox, Role::Sent, Role::Trash, Role::Drafts, Role::Junk, Role::Archive]);
        assert_eq!(role(&polish, "Praca/Archiwum"), None);
        let courier: Vec<Listed> = ["INBOX", "INBOX.Sent", "INBOX.Trash", "INBOX.spam"].iter().map(|path| Listed { path: path.to_string(), delimiter: Some('.'), attributes: Vec::new() }).collect();
        assert_eq!(found(&courier).iter().map(|folder| folder.role).collect::<Vec<_>>(), [Some(Role::Inbox), Some(Role::Sent), Some(Role::Trash), Some(Role::Junk)]);
        assert_eq!(prefix(courier.iter().map(|folder| folder.path.as_str()), Some('.')), "INBOX.");
        assert_eq!(prefix(["INBOX", "Sent"].into_iter(), Some('/')), "");
        assert_eq!(prefix(["INBOX"].into_iter(), Some('/')), "");
    }

    #[test]
    fn an_inbox_is_always_there_and_no_role_is_given_twice() {
        let odd = roles(&[("Sent", "\\Sent"), ("Sent 2", "\\Sent")]);
        assert_eq!(odd, [("INBOX".into(), Some(Role::Inbox)), ("Sent".into(), Some(Role::Sent)), ("Sent 2".into(), None)]);
    }
}
