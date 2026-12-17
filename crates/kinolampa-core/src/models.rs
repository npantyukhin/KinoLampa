use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaCard {
    pub id: i64,
    pub media_type: String, // "movie" | "tv"
    pub title: String,
    pub original_title: String,
    pub year: String,
    pub rating_tmdb: f64,
    pub rating_kp: Option<f64>,
    pub poster_url: String,
    pub backdrop_url: String,
    pub overview: String,
    #[serde(default)]
    pub source: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EpisodeItem {
    pub season: i32,
    pub episode: i32,
    pub title: String,
    #[allow(dead_code)]
    pub overview: String,
    pub air_date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersonCredit {
    pub id: i64,
    pub name: String,
    pub role: String,
    pub photo_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct PersonDetails {
    pub id: i64,
    pub name: String,
    pub birthday: String,
    pub place_of_birth: String,
    pub biography: String,
    pub photo_url: String,
    pub credits: Vec<MediaCard>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct MediaDetails {
    pub card: MediaCard,
    pub runtime: String,
    pub genres: Vec<String>,
    pub director: String,
    pub cast: Vec<String>,
    pub tagline: String,
    pub release_date: String,
    pub budget: String,
    pub countries: Vec<String>,
    pub crew_people: Vec<PersonCredit>,
    pub cast_people: Vec<PersonCredit>,
    pub imdb_id: String,
    pub seasons: Vec<i32>,
    pub episodes: Vec<EpisodeItem>,
    pub collection_parts: Vec<MediaCard>,
    pub collection_title: String,
}

#[derive(Debug, Clone, Default)]
pub struct TorrentItem {
    pub title: String,
    pub magnet: String,
    pub quality: String,
    pub size: String,
    pub seeders: i64,
    #[allow(dead_code)]
    pub peers: i64,
    pub tracker: String,
    pub voices: String,
}
