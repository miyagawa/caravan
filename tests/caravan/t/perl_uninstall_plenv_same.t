# caravan: `caravan perl uninstall VERSION` removes caravan's own perl of that version when plenv
# has one of the same version (or a newer patch release of it) too, and leaves plenv's
use strict;
use Test::More;
use File::Temp ();
use Path::Tiny ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';

my $caravan = Caravan::Test::caravan_bin();
delete @ENV{qw(CARAVAN_PERL PLENV_VERSION PLENV_DIR PERLBREW_ROOT)};

# a perl is a directory with bin/perl: uninstall doesn't run it
sub fake_perl {
    my $dir = Path::Tiny::path(@_);
    $dir->child("bin")->mkpath;
    $dir->child("bin/perl")->spew("");
    $dir;
}

for my $case (["5.44.0", "5.44.0"], ["5.44", "5.44.1"]) {
    my ($spec, $plenv_version) = @$case;
    subtest "uninstall $spec with plenv's $plenv_version" => sub {
        my $app = cli(clean => 1);
        my $home = Path::Tiny->tempdir;
        my $plenv = Path::Tiny->tempdir;
        my $ours = fake_perl($home, "perls", "5.44.0.1");
        my $theirs = fake_perl($plenv, "versions", $plenv_version);
        local $ENV{PLENV_ROOT} = "$plenv";
        local $ENV{HOME} = "$home";
        $app->cmd("env", "CARAVAN_HOME=$home", $caravan, "perl", "uninstall", $spec);
        is $app->exit_code, 0, "found caravan's perl" or diag $app->stderr;
        like $app->stderr, qr/^Removed perl 5\.44\.0\.1 /m, "and says it removed it";
        ok !$ours->exists, "caravan's perl is gone";
        ok $theirs->child("bin/perl")->exists, "plenv's stays";
    };
}

done_testing;
