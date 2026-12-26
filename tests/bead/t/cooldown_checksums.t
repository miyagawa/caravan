# bead: under a cooldown, a public CPAN release MetaCPAN gives no date (never indexed, or
# MetaCPAN can't be reached) is dated by its author directory's CHECKSUMS on www.cpan.org
# (PER-238): the end of its mtime day, UTC. Not listed there, it isn't new; only when the
# file can't be read does it count as too new (cooldown_unknown_date.t).
# A DarkPAN's releases are never looked up there.
# The releases are a stand-in CPAN (Bead::Test::Web): each 1.0 dated 2010 by MetaCPAN.
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';
use Bead::Test::Web;

my $bead = Bead::Test::bead_bin();
# 2026-01-02 12:00 UTC: a release uploaded on 2026-01-01 may be 12 hours old
local $ENV{BEAD_COOLDOWN_NOW} = 1767355200;

sub install {
    my($mirror, $module) = @_;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires '$module';\n");
    $app->cmd($bead, "install", "--cooldown", "1d");
    is $app->exit_code, 0, "install --cooldown" or diag $app->stdout, $app->stderr;
    ($app, $app->dir->child('cpanfile.snapshot')->slurp);
}

my $web = Bead::Test::Web->new;
for my $name (qw(Bead-Test-Old Bead-Test-Fresh Bead-Test-Unlisted)) {
    $web->release($name, '1.0', checksums => '2010-01-01');
}
$web->release('Bead-Test-Old', '2.0', undated => 1, checksums => '2019-05-06');
$web->release('Bead-Test-Fresh', '2.0', undated => 1, checksums => '2026-01-01');
$web->release('Bead-Test-Unlisted', '2.0', undated => 1);

{
    local $ENV{BEAD_TEST_WEB} = $web->dir;
    my $mirror = $web->mirror;

    subtest 'an old upload MetaCPAN has no date for' => sub {
        my($app, $snapshot) = install($mirror, 'Bead::Test::Old');
        like $snapshot, qr/^  Bead-Test-Old-2\.0$/m, "dated by CHECKSUMS: taken";
        unlike $app->stdout . $app->stderr, qr/Skipping/, "nothing skipped" or diag $app->stdout, $app->stderr;
        $app->cmd($bead, "list", "--outdated", "--cooldown", "1d");
        unlike $app->stdout, qr/Bead-Test-Old/, "not outdated" or diag $app->stdout, $app->stderr;
    };

    subtest 'a fresh one' => sub {
        my($app, $snapshot) = install($mirror, 'Bead::Test::Fresh');
        # the end of 2026-01-01 is 12 hours ago; its start would be 36 hours, past the cooldown
        like $snapshot, qr/^  Bead-Test-Fresh-1\.0$/m, "held back: the older release";
        like $app->stderr, qr/^Skipping Bead-Test-Fresh 2\.0 for Bead::Test::Fresh, released 12 hours ago \(cooldown 1d\): using Bead-Test-Fresh-1\.0$/m, "says how old" or diag $app->stdout, $app->stderr;
    };

    # PAUSE lists an upload as it's made: one the file doesn't list isn't new
    subtest 'not in CHECKSUMS either' => sub {
        my($app, $snapshot) = install($mirror, 'Bead::Test::Unlisted');
        like $snapshot, qr/^  Bead-Test-Unlisted-2\.0$/m, "not held back";
        unlike $app->stdout . $app->stderr, qr/Skipping/, "nothing skipped" or diag $app->stdout, $app->stderr;
    };
}

subtest 'MetaCPAN can\'t be reached' => sub {
    my $down = Bead::Test::Web->new;
    $down->release('Bead-Test-Old', '1.0', checksums => '2010-01-01');
    $down->release('Bead-Test-Old', '2.0', checksums => '2019-05-06');
    $down->release('Bead-Test-Fresh', '1.0', checksums => '2010-01-01');
    $down->release('Bead-Test-Fresh', '2.0', checksums => '2026-01-01');
    $down->metacpan_down;
    local $ENV{BEAD_TEST_WEB} = $down->dir;
    my(undef, $snapshot) = install($down->mirror, 'Bead::Test::Old');
    like $snapshot, qr/^  Bead-Test-Old-2\.0$/m, "dated by CHECKSUMS: taken";
    (undef, $snapshot) = install($down->mirror, 'Bead::Test::Fresh');
    like $snapshot, qr/^  Bead-Test-Fresh-1\.0$/m, "a fresh one is still held back";
};

# a DarkPAN's releases go undated and aren't held back for it; www.cpan.org isn't asked
subtest 'a DarkPAN' => sub {
    my $dark = Bead::Test::Web->new;
    # were the CHECKSUMS asked, this date would hold 2.0 back
    $dark->release('Bead-Test-Fresh', '2.0', undated => 1, checksums => '2026-01-01');
    (my $darkpan = $dark->mirror) =~ s{/cpan\.metacpan\.org$}{/darkpan};
    rename "$dark->{dir}/cpan.metacpan.org", "$dark->{dir}/darkpan" or die $!;
    local $ENV{BEAD_TEST_WEB} = $dark->dir;
    my(undef, $snapshot) = install($darkpan, 'Bead::Test::Fresh');
    like $snapshot, qr/^  Bead-Test-Fresh-2\.0$/m, "the DarkPAN's release";
};

done_testing;
