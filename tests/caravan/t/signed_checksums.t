# caravan: before a public CPAN archive's hash is first written to cpanfile.snapshot.sha256, it's
# checked against its author directory's CHECKSUMS, which PAUSE signs. A forged archive is refused
# before its Makefile.PL runs. A release deleted from CPAN isn't listed there: MetaCPAN's sha256
# decides, and `caravan audit` lists it.
# The releases are a stand-in CPAN (Caravan::Test::Web), its CHECKSUMS signed with the test's own key.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use JSON::PP ();

plan skip_all => "needs openssl to sign CHECKSUMS" unless Caravan::Test::Web->can_sign;

my $ran = Path::Tiny->tempfile;

# a CPAN with Caravan-Test-Signed 1.0 (listed unless told otherwise), whose module's archive says when
# its Makefile.PL runs
sub web {
    my %opt = @_;
    my $web = Caravan::Test::Web->new(signed => 1);
    $web->release('Caravan-Test-Other', '1.0', checksums => '2010-01-01');
    $web->release('Caravan-Test-Signed', '1.0', checksums => '2010-01-01',
        files => { 'Makefile.PL' => qq{open my \$f, ">>", "$ran"; print \$f "ran\\n"; close \$f;\nuse ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Signed", VERSION => "1.0");\n} }, %opt);
    $web;
}

sub env { my $web = shift; (CARAVAN_TEST_WEB => $web->dir, CARAVAN_TEST_PAUSE_KEY => $web->pause_key, @_) }

# caravan install of Caravan::Test::Signed from $web, in a home of its own
sub app {
    my $web = shift;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::Test::Signed';\n");
    $ran->spew('');
    $app;
}

sub refused {
    my($web, $like, $name) = @_;
    subtest $name => sub {
        local %ENV = (%ENV, env($web));
        my $app = app($web);
        $app->run_fails("install");
        like $app->stderr . $app->stdout, $like, "says why";
        like $app->stderr . $app->stdout, qr/Caravan-Test-Signed-1\.0/, "names the archive";
        ok !-e $app->dir->child("cpanfile.snapshot.sha256"), "no hash recorded";
        ok !-e $app->dir->child("cpanfile.snapshot"), "no snapshot";
        is $ran->slurp, '', "its Makefile.PL didn't run";
    };
}

# another archive in place of the one the CHECKSUMS lists, as a hijacked mirror would serve
sub forge_archive {
    my $web = shift;
    my $evil = Caravan::Test::Web->new;
    my $path = $evil->release('Caravan-Test-Signed', '1.0', files => { 'lib/Evil.pm' => "package Evil;\n1;\n",
        'Makefile.PL' => qq{open my \$f, ">>", "$ran"; print \$f "evil\\n"; close \$f;\n} });
    Path::Tiny::path($evil->dir, "cpan.metacpan.org/authors/id/$path")->copy(Path::Tiny::path($web->dir, "cpan.metacpan.org/authors/id/$path"));
}

subtest 'signed and listed' => sub {
    my $web = web();
    local %ENV = (%ENV, env($web));
    my $app = app($web);
    $app->run_ok("install");
    like $app->dir->child("cpanfile.snapshot.sha256")->slurp, qr{^[0-9a-f]{64}  C/CA/CARAVANTEST/Caravan-Test-Signed-1\.0\.tar\.gz$}m, "recorded";
    is $ran->slurp, "ran\n", "built";
    unlike $app->stderr, qr/PAUSE/, "nothing said";
    $web->checksums_file->remove;
    $app->run_ok("install");
    ok 1, "a recorded hash is the lock: CHECKSUMS isn't asked for again";
};

{
    my $web = web();
    forge_archive($web);
    refused($web, qr/doesn't match PAUSE's signed CHECKSUMS \(expected sha256 [0-9a-f]{64}, got [0-9a-f]{64}\); refusing/, 'a forged archive');
}
{
    # the forger's CHECKSUMS lists it, with a signature that isn't PAUSE's
    my $web = web();
    my $pause = $web->pause_key;
    $web->new_key;
    $web->write_checksums;
    no warnings 'redefine';
    local *Caravan::Test::Web::pause_key = sub { $pause };
    refused($web, qr/signed with a key this Caravan doesn't know/, 'signed with another key');
}
{
    my $web = web();
    my $f = $web->checksums_file;
    (my $t = $f->slurp) =~ s/('sha256' => ')[0-9a-f]{8}/${1}00000000/g;
    $f->spew($t);
    refused($web, qr/has a bad PGP signature/, 'a changed CHECKSUMS');
}
{
    my $web = web();
    my $f = $web->checksums_file;
    $f->spew($f->slurp =~ /^(\$cksum = .*?^\};\n)/ms);
    refused($web, qr/has no PGP signature/, 'an unsigned CHECKSUMS');
}
{
    my $web = web();
    $web->write_checksums(dir => 'E/EV/EVIL');
    refused($web, qr/is for another directory \(E\/EV\/EVIL\)/, "another author's CHECKSUMS");
}
{
    my $web = web();
    $web->checksums_file->remove;
    refused($web, qr/can't be checked against PAUSE's signed CHECKSUMS: .*has no CHECKSUMS/, 'no CHECKSUMS');
}
# an old CHECKSUMS PAUSE did sign, from before the release
refused(web(checksums => undef, date => '2026-02-01T00:00:00'), qr/was signed before Caravan-Test-Signed-1\.0\.tar\.gz was uploaded/, 'not listed: signed before the upload');
refused(web(checksums => undef, undated => 1), qr/isn't in PAUSE's signed CHECKSUMS for C\/CA\/CARAVANTEST, and MetaCPAN doesn't know it either/, 'not listed, and not on MetaCPAN');
refused(web(checksums => undef, metacpan_sha256 => "0" x 64), qr/doesn't match MetaCPAN/, "not listed, and not MetaCPAN's");

subtest 'deleted from CPAN' => sub {
    my $web = web(checksums => undef);
    local %ENV = (%ENV, env($web));
    my $app = app($web);
    $app->run_ok("install");
    like $app->stderr, qr/^! Not in PAUSE's signed CHECKSUMS \(deleted from CPAN\), so checked against MetaCPAN's sha256, which isn't signed: Caravan-Test-Signed-1\.0\./m, "says so";
    is scalar(() = $app->stderr =~ /Not in PAUSE's/g), 1, "once";
    like $app->dir->child("cpanfile.snapshot.sha256")->slurp, qr/Caravan-Test-Signed-1\.0/, "recorded";
};

subtest 'the first host is behind' => sub {
    my $web = web(undated => 1);
    my $new = $web->checksums_file->slurp;
    my $other = Path::Tiny::path($web->dir, "cpan.metacpan.org/authors/id/C/CA/CARAVANTEST/CHECKSUMS");
    delete $web->{checksums}{'Caravan-Test-Signed-1.0.tar.gz'};
    $web->write_checksums(time => 1767000000);
    $other->spew($new);
    local %ENV = (%ENV, env($web));
    my $app = app($web);
    $app->run_ok("install");
    unlike $app->stderr, qr/PAUSE/, "the second one lists it";
};

# the lock has PAUSE's hash for it, or nothing yet
for my $locked (0, 1) { subtest 'a build made before' . ($locked ? ', its archive locked' : '') => sub {
    $ran->remove;
    my $web = web();
    forge_archive($web);
    my $app = app($web);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::Test::Other';\n");
    local %ENV = (%ENV, env($web));
    # another author's archive in its place, built with the check off
    my $p = Path::Tiny::path($web->dir, "cpan.metacpan.org/authors/id/C/CA/CARAVANTEST/Caravan-Test-Other-1.0.tar.gz");
    my $good = $p->slurp_raw;
    my $evil = Caravan::Test::Web->new;
    my $path = $evil->release('Caravan-Test-Other', '1.0', files => { 'lib/Evil.pm' => "package Evil;\n1;\n" });
    Path::Tiny::path($evil->dir, "cpan.metacpan.org/authors/id/$path")->copy($p);
    {
        local $ENV{CARAVAN_NO_SIGNATURES} = 1;
        $app->run_ok("install");
        ok -e $app->dir->child("cpanfile.snapshot.sha256"), "CARAVAN_NO_SIGNATURES=1 records it";
    }
    $app->dir->child($_)->remove for qw(cpanfile.snapshot.sha256 cpanfile.snapshot);
    $app->dir->child(".caravan")->remove_tree;
    $p->spew_raw($good);
    $app->run_fails("install");
    like $app->stderr, qr/Caravan-Test-Other-1\.0\.tar\.gz doesn't match PAUSE's signed CHECKSUMS.*\n.*built before in \S+Caravan-Test-Other-1\.0$/m, "the build isn't used";
    ok !-e $app->dir->child("cpanfile.snapshot.sha256"), "no hash recorded";

    # a dist that needs it: not on its PERL5LIB, but built again from a checked download
    $web->release('Caravan-Test-Needs', '1.0', checksums => '2010-01-01', requires => { 'Caravan::Test::Other' => 1 },
        files => { 'Makefile.PL' => qq{open my \$f, ">>", "$ran"; print \$f eval { require Evil } ? "evil\\n" : "clean\\n"; close \$f;\nuse ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Needs", VERSION => "1.0", CONFIGURE_REQUIRES => { "Caravan::Test::Other" => 1 }, PREREQ_PM => { "Caravan::Test::Other" => 1 });\n} });
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::Test::Needs';\n");
    my $sha = Digest::SHA::sha256_hex($good);
    $app->write_file('cpanfile.snapshot.sha256', "$sha  C/CA/CARAVANTEST/Caravan-Test-Other-1.0.tar.gz\n") if $locked;
    $app->run_ok("install");
    is $ran->slurp, "clean\n", "the forged build wasn't there for Makefile.PL";
    like $app->dir->child("cpanfile.snapshot.sha256")->slurp, qr/^$sha  \S+Other-1\.0\.tar\.gz$/m, "PAUSE's archive's hash";
} }

subtest 'caravan audit' => sub {
    my $web = web(checksums => undef);
    local %ENV = (%ENV, env($web));
    my $app = app($web);
    # no advisories to read: the archives are what's checked here
    $app->write_file('feed.json', '{}');
    local $ENV{CARAVAN_AUDIT_FEED_URL} = "file://" . $app->dir->child('feed.json');
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::Test::Signed';\nrequires 'Caravan::Test::Other';\n");
    $app->run_ok("install");
    $app->run_ok("audit");
    like $app->stdout, qr/^1 of the 2 archives in cpanfile\.snapshot\.sha256 matches PAUSE's signed CHECKSUMS$/m, "the signed ones counted";
    like $app->stdout, qr{^1 archive not listed there .*:\n  C/CA/CARAVANTEST/Caravan-Test-Signed-1\.0\.tar\.gz$}m, "the others listed";
    my $lock = $app->dir->child("cpanfile.snapshot.sha256");
    (my $t = $lock->slurp) =~ s/^[0-9a-f]{64}(?=  \S+Other)/"0" x 64/me;
    $lock->spew($t);
    $app->run_fails("audit", "--json");
    my $json = JSON::PP::decode_json($app->stdout)->{archives};
    is $json->{signed}, 0;
    is_deeply [ map $_->{pathname}, @{$json->{failed}} ], ['C/CA/CARAVANTEST/Caravan-Test-Other-1.0.tar.gz'], "a hash that isn't PAUSE's fails";
};

done_testing;
