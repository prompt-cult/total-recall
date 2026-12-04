# Local preview of the generated documentation site.
#
# Build the book first, then run:
#   docker build -t total-recall-docs .
#   docker run --rm -p 8080:80 total-recall-docs
# Open http://localhost:8080/
FROM nginx:alpine
COPY _book /usr/share/nginx/html
