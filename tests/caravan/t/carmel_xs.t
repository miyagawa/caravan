# caravan: an XS module (Digest::SHA1, no pure-Perl fallback) builds and loads under caravan
# exec. From Carmel's t/xs.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'XS module' => sub {
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Digest::SHA1';
EOF

    $app->run_ok("install");
    $app->run_ok("exec", "perl", "-e", "use Digest::SHA1; print 'ok ', Digest::SHA1::sha1_hex('abc'), ' ', \$INC{'Digest/SHA1.pm'}");

    like $app->stdout, qr{^ok a9993e364706816aba3e25717850c26c9cd0d89d \S*/builds/\S*/Digest-SHA1-[^/]+/blib/lib/Digest/SHA1\.pm$} or diag $app->stderr;
};

done_testing;
