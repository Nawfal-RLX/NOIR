import { LibraryPage } from './LibraryPage';

export const AllLibraryPage = () => <LibraryPage title="Library" />;
export const MoviesPage = () => (
  <LibraryPage title="Movies" categories={['movie']} empty={{ title: 'No movies yet', text: 'Folders named like "Dune (2021),movie" show up here.' }} />
);
export const SeriesPage = () => (
  <LibraryPage title="Series" categories={['series']} empty={{ title: 'No series yet', text: 'Folders named like "Breaking Bad,series" show up here.' }} />
);
export const AnimePage = () => (
  <LibraryPage
    title="Anime"
    categories={['anime', 'anime-movie']}
    splitCategories
    empty={{ title: 'No anime yet', text: 'Folders named like "Naruto,anime" or "Your Name,anime-movie" show up here.' }}
  />
);
export const AnimeMoviesPage = () => (
  <LibraryPage
    title="Anime movies"
    categories={['anime-movie']}
    empty={{ title: 'No anime movies yet', text: 'Folders named like "Your Name,anime-movie" show up here.' }}
  />
);
export const RecentPage = () => (
  <LibraryPage
    title="Recently added"
    defaultSort="recentlyAdded"
    defaultRecent
    empty={{
      title: 'Nothing new in the last 30 days',
      text: 'Titles NOIR found in the last 30 days show up here. Switch "Recently added" off above to see everything, newest first.',
    }}
  />
);
export const FavoritesPage = () => (
  <LibraryPage title="Favorites" favoritesOnly empty={{ title: 'No favorites yet', text: 'Press the heart on any title to keep it close.' }} />
);
