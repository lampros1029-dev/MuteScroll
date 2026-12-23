//! Resource URIs for libraries and transcripts. Tools stand alone when a client hides resources.

pub fn library_uri(id: &str) -> String {
    format!("mutescroll-desktop://library/{id}")
}

pub fn transcript_uri(id: &str) -> String {
    format!("mutescroll-desktop://transcript/{id}")
}
