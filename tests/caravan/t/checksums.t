# caravan: before a public CPAN archive's hash is first written to cpanfile.snapshot.sha256, it's
# compared with its author directory's CHECKSUMS on www.cpan.org. Another hash there is refused before
# the archive's Makefile.PL runs; an archive that isn't listed installs. With
# verify-pause-signatures = true in caravan.toml, the archive must be listed in a CHECKSUMS signed with PAUSE's key.
# The releases are a stand-in CPAN (Caravan::Test::Web), its CHECKSUMS signed with the test's own key.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use JSON::PP ();

plan skip_all => "needs openssl to sign CHECKSUMS" unless Caravan::Test::Web->can_sign;

my $ran = Path::Tiny->tempfile;
my $SIGNED = "[install]\nverify-pause-signatures = true\n";

# a CPAN with Caravan-Test-Signed 1.0 (listed unless told otherwise), whose archive says when its
# Makefile.PL runs
sub web {
    my %opt = @_;
    my $web = Caravan::Test::Web->new(signed => 1);
    $web->release('Caravan-Test-Other', '1.0', checksums => '2010-01-01');
    $web->release('Caravan-Test-Signed', '1.0', checksums => '2010-01-01',
        files => { 'Makefile.PL' => qq{open my \$f, ">>", "$ran"; print \$f "ran\\n"; close \$f;\nuse ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Signed", VERSION => "1.0");\n} }, %opt);
    $web->{pause} = $web->pause_key;
    $web;
}

sub env { my $web = shift; (CARAVAN_TEST_WEB => $web->dir, CARAVAN_TEST_PAUSE_KEY => $web->{pause}) }

# a project that needs Caravan::Test::Signed from $web, in a home of its own
sub app {
    my($web, $toml) = @_;
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::Test::Signed';\n");
    $app->write_file('caravan.toml', $toml) if $toml;
    $ran->spew('');
    $app;
}

sub installs {
    my($web, $toml, $name) = @_;
    subtest $name => sub {
        local %ENV = (%ENV, env($web));
        my $app = app($web, $toml);
        $app->run_ok("install");
        like $app->dir->child("cpanfile.snapshot.sha256")->slurp, qr{^[0-9a-f]{64}  C/CA/CARAVANTEST/Caravan-Test-Signed-1\.0\.tar\.gz$}m, "recorded";
        unlike $app->stderr, qr/CHECKSUMS|PAUSE/, "nothing said";
    };
}

sub refused {
    my($web, $toml, $like, $name) = @_;
    subtest $name => sub {
        local %ENV = (%ENV, env($web));
        my $app = app($web, $toml);
        $app->run_fails("install");
        like $app->stderr . $app->stdout, $like, "says why";
        like $app->stderr . $app->stdout, qr/Caravan-Test-Signed-1\.0/, "names the archive";
        ok !-e $app->dir->child($_), "no $_" for qw(cpanfile.snapshot.sha256 cpanfile.snapshot);
        is $ran->slurp, '', "its Makefile.PL didn't run";
    };
}

# another archive in place of $name's, which CHECKSUMS doesn't match
sub forge_archive {
    my($web, $name) = (@_, 'Caravan-Test-Signed');
    my $evil = Caravan::Test::Web->new;
    my $path = $evil->release($name, '1.0', files => { 'lib/Evil.pm' => "package Evil;\n1;\n" });
    Path::Tiny::path($evil->dir, "cpan.metacpan.org/authors/id/$path")->copy(Path::Tiny::path($web->dir, "cpan.metacpan.org/authors/id/$path"));
    $web;
}

# what can be wrong with a CHECKSUMS
sub changed { my $f = $_[0]->checksums_file; (my $t = $f->slurp) =~ s/('mtime' => ')2010/${1}2011/g; $f->spew($t); $_[0] }
sub unsigned { my $f = $_[0]->checksums_file; $f->spew($f->slurp =~ /^(\$cksum = .*?^\};\n)/ms); $_[0] }
sub other_key { $_[0]->new_key; $_[0]->write_checksums; $_[0] }
sub other_dir { $_[0]->write_checksums(dir => 'E/EV/EVIL'); $_[0] }
sub none { $_[0]->checksums_file->remove; $_[0] }

for my $t (
    [ 'signed and listed', web() ],
    [ 'not listed', web(checksums => undef), qr/doesn't list it\. It was deleted from CPAN/ ],
    [ 'no CHECKSUMS', none(web()), qr/www\.cpan\.org has no CHECKSUMS/ ],
    [ 'a key Caravan does not know', other_key(web()), qr/its CHECKSUMS names a signing key this Caravan doesn't know \([0-9A-F]+\)\n.*may be its new key\. Or www\.cpan\.org may be compromised\.\nUpdate Caravan .*CARAVAN_VERIFY_PAUSE_SIGNATURES=0 turns/s ],
    [ 'a changed CHECKSUMS', changed(web()), qr/has a bad PGP signature/ ],
    [ 'an unsigned CHECKSUMS', unsigned(web()), qr/has no PGP signature/ ],
    [ "another author's CHECKSUMS", other_dir(web()), qr/is for another directory/ ],
) {
    my($name, $web, $refused) = @$t;
    installs($web, undef, $name);
    $refused ? refused($web, $SIGNED, $refused, "$name, verify-pause-signatures = true") : installs($web, $SIGNED, "$name, verify-pause-signatures = true");
}
refused(forge_archive(web()), $_, qr/doesn't match the CHECKSUMS on www\.cpan\.org \(expected sha256 [0-9a-f]{64}, got [0-9a-f]{64}\); refusing/, 'a forged archive' . ($_ ? ', verify-pause-signatures = true' : '')) for undef, $SIGNED;
refused(forge_archive(unsigned(web())), undef, qr/doesn't match the CHECKSUMS/, 'a forged archive, and an unsigned CHECKSUMS');

subtest 'the lock' => sub {
    my $web = web();
    local %ENV = (%ENV, env($web));
    my $app = app($web, $SIGNED);
    $app->run_ok("install");
    none($web);
    $app->dir->child(".caravan")->remove_tree;
    $app->run_ok("install");
    ok 1, "CHECKSUMS isn't asked about a recorded hash";
};

subtest 'the note on an unknown key' => sub {
    my $web = other_key(web());
    local %ENV = (%ENV, env($web));
    my $app = app($web, $SIGNED);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::Test::Signed';\nrequires 'Caravan::Test::Other';\n");
    $app->run_fails("install");
    is scalar(() = $app->stderr =~ /^error: .*a signing key this Caravan/mg), 2, "two archives";
    is scalar(() = $app->stderr =~ /^PAUSE changes its signing key/mg), 1, "said once";
};

subtest 'environment variables' => sub {
    my $web = other_key(web());
    local %ENV = (%ENV, env($web));
    my $app = app($web, $SIGNED);
    {
        local $ENV{CARAVAN_VERIFY_PAUSE_SIGNATURES} = 0;
        $app->run_ok("install");
        ok -e $app->dir->child("cpanfile.snapshot.sha256"), "CARAVAN_VERIFY_PAUSE_SIGNATURES=0 wins over caravan.toml";
    }
    $app = app($web);
    {
        local $ENV{CARAVAN_VERIFY_PAUSE_SIGNATURES} = 1;
        $app->run_fails("install");
        like $app->stderr, qr/a signing key this Caravan doesn't know/, "CARAVAN_VERIFY_PAUSE_SIGNATURES=1";
    }
    forge_archive($web);
    $app = app($web);
    local $ENV{CARAVAN_NO_INTEGRITY} = 1;
    $app->run_ok("install");
    ok !-e $app->dir->child("cpanfile.snapshot.sha256"), "CARAVAN_NO_INTEGRITY=1 checks and records nothing";
};

# verify-pause-signatures = true, and a build of a forged archive in the artifact repository; the lock has PAUSE's
# hash for it, or nothing yet
for my $locked (0, 1) { subtest 'a build made before' . ($locked ? ', its archive locked' : '') => sub {
    $ran->remove;
    my $web = web();
    my $app = app($web, $SIGNED);
    $app->write_cpanfile("mirror '" . $web->mirror . "';\nrequires 'Caravan::Test::Other';\n");
    local %ENV = (%ENV, env($web));
    my $p = Path::Tiny::path($web->dir, "cpan.metacpan.org/authors/id/C/CA/CARAVANTEST/Caravan-Test-Other-1.0.tar.gz");
    my $good = $p->slurp_raw;
    my $sums = $web->checksums_file->slurp;
    forge_archive(none($web), 'Caravan-Test-Other');
    {
        local $ENV{CARAVAN_VERIFY_PAUSE_SIGNATURES} = 0;
        $app->run_ok("install");
    }
    $app->dir->child($_)->remove for qw(cpanfile.snapshot.sha256 cpanfile.snapshot);
    $app->dir->child(".caravan")->remove_tree;
    $p->spew_raw($good);
    $web->checksums_file->spew($sums);
    $app->run_fails("install");
    like $app->stderr, qr/Caravan-Test-Other-1\.0\.tar\.gz doesn't match the CHECKSUMS.*\n.*built before in \S+Caravan-Test-Other-1\.0$/m, "the build isn't used";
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
    $app->run_ok("audit", "--json");
    ok !exists JSON::PP::decode_json($app->stdout)->{archives}, "archives aren't checked by default";
    $app->write_file('caravan.toml', $SIGNED);
    $app->run_fails("audit");
    like $app->stdout, qr/^1 of the 2 archives in cpanfile\.snapshot\.sha256 matches PAUSE's signed CHECKSUMS$/m, "the signed ones counted";
    $app->run_fails("audit", "--json");
    my $json = JSON::PP::decode_json($app->stdout)->{archives};
    is $json->{signed}, 1;
    is_deeply [ map $_->{pathname}, @{$json->{failed}} ], ['C/CA/CARAVANTEST/Caravan-Test-Signed-1.0.tar.gz'], "one without a signature fails";
};

done_testing;
