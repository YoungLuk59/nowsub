const params = new URLSearchParams(location.search);
if (params.has('api') || params.has('port')) location.replace('/s/' + location.search);
