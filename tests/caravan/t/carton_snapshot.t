# caravan: `caravan install` writes cpanfile.snapshot the same, byte for byte, each time it
# resolves the project afresh, and reads one with CRLF line endings. Ported from Carton
# xt/cli/snapshot.t; its two snapshots that don't parse (an unknown format version, an
# unknown field) are in errors.t.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

subtest 'snapshot file has canonical representation' => sub {
    my $app = cli();
    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.11';
requires 'Getopt::Long', '2.41';
EOF

    $app->run_ok("install");
    my $content = $app->dir->child('cpanfile.snapshot')->slurp_raw;
    like $content, qr/^  Try-Tiny-0\.11$/m, "the snapshot has Try-Tiny-0.11";
    for (1..3) {
        $app->dir->child('cpanfile.snapshot')->remove;
        $app->run_ok("install");
        is $app->dir->child('cpanfile.snapshot')->slurp_raw, $content, "rewritten byte for byte";
    }
};

subtest 'snapshot file support separate CRLF' => sub {
    my $app = cli();
    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny', '== 0.11';
requires 'Getopt::Long', '2.41';
EOF

    $app->run_ok("install");
    my $content = $app->dir->child('cpanfile.snapshot')->slurp_raw;
    (my $crlf = $content) =~ s/\n/\r\n/g;
    $app->write_file('cpanfile.snapshot', $crlf);

    $app->run_ok("install", "--frozen", "-q");
    is $app->stderr, "", "no warning or error";
    $app->run_ok("exec", "perl", "-MTry::Tiny", "-e", 'print Try::Tiny->VERSION');
    is $app->stdout, "0.11", "exec loads the snapshot's Try::Tiny 0.11";

    $app->run_ok("install", "-q");
    is $app->stderr, "", "nor from a plain install";
    (my $now = $app->dir->child('cpanfile.snapshot')->slurp_raw) =~ s/\r\n/\n/g;
    is $now, $content, "the snapshot keeps its versions";
};

done_testing;
