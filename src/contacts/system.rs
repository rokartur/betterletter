//! The address book of macOS, read through its Contacts framework.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::sync::mpsc;

use betterletter_core::Address;
use block2::RcBlock;
use objc2::AnyThread as _;
use objc2::rc::Retained;
use objc2::runtime::{Bool, NSObjectProtocol, ProtocolObject};
use objc2_contacts::{
    CNAuthorizationStatus, CNContact, CNContactEmailAddressesKey, CNContactFamilyNameKey, CNContactFetchRequest, CNContactGivenNameKey, CNContactNicknameKey, CNContactOrganizationNameKey,
    CNContactStore, CNContactStoreDidChangeNotification, CNContactThumbnailImageDataKey, CNEntityType, CNKeyDescriptor,
};
use objc2_foundation::{NSArray, NSError, NSNotification, NSNotificationCenter};

use super::{Access, Book, Group, Person, picture};

pub fn access() -> Access {
    // The system ends a program that asks without a reason, and only a bundle has a place to give one.
    if !crate::native::is_bundled() {
        return Access::None;
    }
    // SAFETY: may be called on any thread.
    match unsafe { CNContactStore::authorizationStatusForEntityType(CNEntityType::Contacts) } {
        CNAuthorizationStatus::NotDetermined => Access::Unasked,
        CNAuthorizationStatus::Authorized | CNAuthorizationStatus::Limited => Access::Open,
        _ => Access::Closed,
    }
}

/// Has the system ask the user, and waits for them.
fn ask(store: &CNContactStore) -> bool {
    let (tell, told) = mpsc::channel();
    let done = RcBlock::new(move |granted: Bool, _: *mut NSError| _ = tell.send(granted.as_bool()));
    // SAFETY: the block takes what the method calls it with, from whatever thread.
    unsafe { store.requestAccessForEntityType_completionHandler(CNEntityType::Contacts, &done) };
    told.recv().unwrap_or(false)
}

/// The names of `person` as one: a company has no other.
fn name(person: &CNContact) -> String {
    // SAFETY: all of these were asked for.
    let (given, family, nickname, company) = unsafe { (person.givenName(), person.familyName(), person.nickname(), person.organizationName()) };
    let full = format!("{given} {family}").trim().to_string();
    [full, nickname.to_string(), company.to_string()].into_iter().find(|name| !name.is_empty()).unwrap_or_default()
}

fn read_person(person: &CNContact) -> Person {
    // SAFETY: both were asked for.
    let (emails, image) = unsafe { (person.emailAddresses(), person.thumbnailImageData()) };
    // SAFETY: the value is of the type the list says.
    let emails = emails.iter().map(|email| unsafe { email.value() }.to_string()).collect();
    Person { name: name(person), emails, picture: image.and_then(|image| picture(image.to_vec())) }
}

/// Everyone with an address, and the groups. Asks the user first when nobody has yet, so this is not for the main
/// thread. Empty when the app may not look.
pub fn read() -> Book {
    // SAFETY: the store may be used on any thread, and the keys are those the framework names.
    unsafe {
        let store = CNContactStore::new();
        if !ask(&store) {
            return Book::default();
        }
        let keys = [CNContactGivenNameKey, CNContactFamilyNameKey, CNContactNicknameKey, CNContactOrganizationNameKey, CNContactEmailAddressesKey, CNContactThumbnailImageDataKey];
        let keys: Vec<&ProtocolObject<dyn CNKeyDescriptor>> = keys.into_iter().map(ProtocolObject::from_ref).collect();
        let keys = NSArray::from_slice(&keys);
        let people = RefCell::new(Vec::new());
        let each = |person: NonNull<CNContact>, _: NonNull<Bool>| {
            let person = read_person(person.as_ref());
            if !person.emails.is_empty() {
                people.borrow_mut().push(person);
            }
        };
        let request = CNContactFetchRequest::initWithKeysToFetch(CNContactFetchRequest::alloc(), &keys);
        store.enumerateContactsWithFetchRequest_error_usingBlock(&request, None, &block2::StackBlock::new(each));
        let mut groups = Vec::new();
        for group in store.groupsMatchingPredicate_error(None).iter().flat_map(|groups| groups.iter()) {
            let inside = CNContact::predicateForContactsInGroupWithIdentifier(&group.identifier());
            let Ok(members) = store.unifiedContactsMatchingPredicate_keysToFetch_error(&inside, &keys) else { continue };
            // The first address of each, as Mail does it.
            let members = members.iter().map(|member| read_person(&member)).filter_map(|member| Some(Address::new(&member.name, member.emails.first()?)));
            groups.push(Group { name: group.name().to_string(), people: members.collect() });
        }
        Book { people: people.into_inner(), groups }
    }
}

/// Listens as long as it lives.
pub struct Listener(Retained<ProtocolObject<dyn NSObjectProtocol>>);

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: this is what the center gave for the block.
        unsafe { NSNotificationCenter::defaultCenter().removeObserver(self.0.as_ref()) };
    }
}

/// Tells `changed` whenever the address book does, in this app or in another.
pub fn listen(changed: async_channel::Sender<()>) -> Option<Listener> {
    let tell = RcBlock::new(move |_: NonNull<NSNotification>| _ = changed.try_send(()));
    // SAFETY: the block may be called from any thread, for a channel can.
    Some(Listener(unsafe { NSNotificationCenter::defaultCenter().addObserverForName_object_queue_usingBlock(Some(CNContactStoreDidChangeNotification), None, None, &tell) }))
}
