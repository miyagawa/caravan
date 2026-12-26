use strict;
use Bead::Test::Cpanm;
site_perl_required();
use Test::More;

{
    # an older release cpanmetadb's history places on BackPAN: the configured mirror
    # is tried first, and has it (cpanminus #703)
    run 'Net::LDAP::Server::Test@0.14';
    like last_build_log, qr/Fetching \S+Net-LDAP-Server-Test-0\.14\.tar\.gz\n-> OK/;
    unlike last_build_log, qr/Fetching .*backpan/;
}

{
    # --dev shouldn't search for backpan
    run '--info', '--dev', 'Test::More';
    unlike last_build_log, qr/backpan/;
}

{
    my $out = run '--info', 'Moose::Util::TypeConstraints~<=2.0402';
    like $out, qr/Moose-2.0402/;
}

done_testing;

