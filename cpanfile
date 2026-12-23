requires 'perl', 'v5.42.3';

requires 'Plack', '1.0048';
requires 'Plack::Request';
requires 'Router::Simple';
requires 'Digest::SHA';
requires 'File::Slurper';
requires 'CPAN::Common::Index', '0.006';
requires 'CPAN::DistnameInfo';
requires 'Path::Tiny';

requires 'DBI';
requires 'DBD::SQLite';
requires 'DBIx::Simple';

requires 'Starman', 0.4015;
requires 'Server::Starter', 0.14;
requires 'Net::Server::SS::PreFork';

requires 'Amazon::S3', '==0.45';
requires 'CPAN::DistnameInfo';
requires 'File::pushd';
requires 'Net::Subnet';

requires 'Module::CoreList', '5.20220420';

on test => sub {
    requires 'YAML';
};
