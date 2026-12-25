-- You can run this script directly to see how data is queried in this database.
-- Press "ctrl/cmd+enter" to run the query and see the results. Yum.

-- Other stuff to try:
-- <= Double click a table in the sidebar to view (and edit!) data
-- <= Click "Saved queries" in the sidebar to see saved queries


SELECT
    cheeses.id AS CheeseId,
    cheeses.name AS Cheese,
    cheeses.cheese_type AS Type,
    cheeses.description AS Description,
    countries.id AS CountryId,
    countries.name AS OriginCountry
FROM
    cheeses
JOIN
    countries ON cheeses.origin_country_id = countries.id;

-- Links:
-- Website: https://github.com/naufalzhafran/selisik-app
