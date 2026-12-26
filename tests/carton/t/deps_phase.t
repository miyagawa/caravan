# Ported from Carton xt/cli/deps_phase.t
use strict;
use Test::More;
use Bead::Test::CLI 'carton';

{
    my $app = cli();

    $app->write_cpanfile(<<EOF);
on test => sub {
    requires 'Test::NoWarnings';
    recommends 'Test::Pretty';
};
on develop => sub {
    requires 'Path::Tiny';
};
EOF

    $app->run("install");

    $app->run("list");
    like $app->stdout, qr/Test-NoWarnings/;
    like $app->stdout, qr/Path-Tiny/;
    unlike $app->stdout, qr/Test-Pretty/;
}

# cpanm --installdeps, which Carton runs, installs the build phase too: it's in local/ and
# the snapshot, so carton check passes on the snapshot
{
    my $app = cli();

    $app->write_cpanfile(<<EOF);
requires 'Try::Tiny';
on build => sub {
    requires 'Hash::MultiValue';
};
EOF

    $app->run_ok("install");
    like $app->dir->child("cpanfile.snapshot")->slurp, qr/Hash-MultiValue/;
    ok -e $app->dir . "/local/lib/perl5/Hash/MultiValue.pm", "in local/";
    $app->run_ok("check");
}

done_testing;



