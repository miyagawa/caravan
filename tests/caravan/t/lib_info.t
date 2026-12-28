# caravan: caravan lib info TARGET describes the release caravan lib install would pick, and what the
# perl or the local::lib has of it (PER-248). It downloads no archive: the abstract, license
# and requirements come from a build in the artifact repository. Public CPAN's releases get
# their date from MetaCPAN; a private index's get nothing from a public service; --offline
# reads the cached index only. The releases are a stand-in CPAN (Caravan::Test::Web).
use strict;
use Test::More;
use JSON::PP ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-LibDep', '0.5');
$web->release('Caravan-Test-LibInfo', '1.0',
    abstract => 'A release to describe',
    requires => { 'Caravan::Test::LibDep' => '0.2', 'Carp' => 0, 'Caravan::Test::LibMissing' => '1.0' },
    packages => { 'Caravan::Test::LibInfo::Extra' => '0.1' },
    resources => { repository => { type => 'git', url => 'https://example.com/libinfo.git' } },
);
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;
my @cpan = ("--default-index", $mirror);
my $json = sub { my $app = shift; eval { JSON::PP->new->decode($app->stdout) } or do { diag $@, $app->stdout, $app->stderr; {} } };

my $app = cli(clean => 1);

subtest 'no build: the index fields and the installed state' => sub {
    $app->run_ok("lib", "info", "-L", "extlib", @cpan, "Caravan::Test::LibInfo");
    my $out = $app->stdout;
    like $out, qr{\ACaravan::Test::LibInfo 1\.0\nrelease:    CARAVANTEST/Caravan-Test-LibInfo-1\.0\.tar\.gz \(\S+\), released 2010-01-01\ninstalled:  no \(in \S+/extlib\)\n}, "the release, its date from MetaCPAN, and that it isn't installed" or diag $out;
    like $out, qr{^build:      none of Caravan-Test-LibInfo-1\.0 in \S+/builds: the abstract, license and requirements come from a build$}m, "says what a build would add" or diag $out;
    unlike $out, qr/^(license|requires|provides)/m, "and has no metadata";
    like $out, qr/^note: caravan lib install -L \S+extlib --default-index \Q$mirror\E Caravan::Test::LibInfo installs 1\.0$/m, "the install that picks the same release: its destination and index";
    is $app->stderr, "", "nothing on stderr outside a project";
    ok !glob($app->dir->child(".state/cache") . "/dists/*/*/*/*/Caravan-Test-LibInfo*"), "no archive is downloaded";
    ok !$app->dir->child("extlib")->exists, "nothing is installed";

    $app->run_ok("lib", "info", "--json", "-L", "extlib", @cpan, "Caravan/Test/LibInfo/Extra.pm");
    my $j = $json->($app);
    is $j->{module}, "Caravan::Test::LibInfo::Extra", "Foo/Bar.pm is Foo::Bar";
    is $j->{version}, "0.1";
    is $j->{dist}{pathname}, "C/CA/CARAVANTEST/Caravan-Test-LibInfo-1.0.tar.gz";
    is $j->{source}{type}, "index";
    ok $j->{source}{public};
    is $j->{release_date}, "2010-01-01";
    is $j->{metadata_from}, undef;
    is $j->{abstract}, undef;
    is_deeply $j->{requires}, [];
    is $j->{installed}, undef;
    is $j->{required_by}, undef, "no required_by outside a project";
    is $j->{build}, undef;
};

subtest 'with a build, and installed' => sub {
    $web->release('Caravan-Test-LibMissing', '1.0');
    $app->run_ok("lib", "install", "-L", "extlib", @cpan, "Caravan::Test::LibInfo");
    $app->run_ok("lib", "info", "-L", "extlib", @cpan, "Caravan::Test::LibInfo");
    my $out = $app->stdout;
    like $out, qr/\ACaravan::Test::LibInfo 1\.0\nA release to describe\nrelease: /, "the abstract, from the build" or diag $out;
    like $out, qr{^installed:  1\.0 in \S+/extlib/lib/perl5/Caravan/Test/LibInfo\.pm \(Caravan-Test-LibInfo-1\.0, install\.json\)$}m, "the installed copy and its record" or diag $out;
    like $out, qr/^license:    perl_5$/m;
    like $out, qr{^repository: https://example\.com/libinfo\.git$}m;
    like $out, qr/^requires: +\S+extlib has\n  Caravan::Test::LibDep >= 0\.2 +0\.5\n  Caravan::Test::LibMissing >= 1\.0 +1\.0\n  Carp +core [\d._]+\n  also: /m, "what the local::lib has for each requirement" or diag $out;
    like $out, qr/^provides:   2 packages \(--all lists them\)$/m;
    like $out, qr{^build:      \S+/CARAVANTEST/Caravan-Test-LibInfo-1\.0$}m;
    like $out, qr/^note: 1\.0 is installed: caravan lib install -L \S+ --default-index \S+ Caravan::Test::LibInfo has nothing to do$/m;

    # another local::lib has none of it
    $app->run_ok("lib", "info", "-L", "other", "--json", @cpan, "Caravan::Test::LibInfo");
    my $j = $json->($app);
    is $j->{installed}, undef;
    my %req = map { ("$_->{phase} $_->{module}" => $_) } @{ $j->{requires} };
    is $req{"runtime Caravan::Test::LibDep"}{have}, undef, "a requirement that's missing there";
    ok $req{"runtime Carp"}{have}{core}, "and one that's core";
    is $j->{metadata_from}, "MYMETA.json";

    $app->run_ok("lib", "info", "-L", "extlib", "--json", @cpan, "Caravan::Test::LibInfo");
    $j = $json->($app);
    is $j->{installed}{where}, "local_lib";
    is $j->{installed}{version}, "1.0";
    is $j->{installed}{record}, "install.json";
    like $j->{installed}{file}, qr{/extlib/lib/perl5/Caravan/Test/LibInfo\.pm$};

    # the site library, which CARAVAN_TEST_SITE_DIR stands in for
    local $ENV{CARAVAN_TEST_SITE_DIR} = $app->dir->child("extlib")->stringify;
    $app->run_ok("lib", "info", @cpan, "Caravan::Test::LibInfo");
    like $app->stdout, qr{^installed:  1\.0 in \S+/Caravan/Test/LibInfo\.pm }m, "the perl's site library" or diag $app->stdout;
    like $app->stdout, qr/^requires: +perl [\d.]+ has$/m;
};

subtest 'versions, ranges and the cooldown' => sub {
    $web->release('Caravan-Test-LibInfo', '2.0', undated => 1);
    $app->run_ok("lib", "info", "-L", "extlib", @cpan, "Caravan::Test::LibInfo");
    like $app->stdout, qr{\ACaravan::Test::LibInfo 2\.0\nrelease:    CARAVANTEST/Caravan-Test-LibInfo-2\.0\.tar\.gz \(\S+\)\ninstalled:  1\.0 in }, "the latest release; no date when MetaCPAN has none" or diag $app->stdout;
    like $app->stdout, qr/^note: caravan lib install -L \S+ --default-index \S+ Caravan::Test::LibInfo upgrades 1\.0 to 2\.0$/m;

    $app->run_ok("lib", "info", "-L", "extlib", @cpan, 'Caravan::Test::LibInfo@1.0');
    like $app->stdout, qr{^release:    CARAVANTEST/Caravan-Test-LibInfo-1\.0\.tar\.gz \(\S+\), released 2010-01-01; latest 2\.0$}m, "Foo\@1.0: that release, and what's latest" or diag $app->stdout, $app->stderr;

    $app->run_ok("lib", "info", "-L", "extlib", @cpan, 'Caravan::Test::LibInfo>=0.5,<2');
    like $app->stdout, qr{^release:    CARAVANTEST/Caravan-Test-LibInfo-1\.0\.tar\.gz }m, "a range: the newest release in it" or diag $app->stdout, $app->stderr;
    like $app->stdout, qr/^note: 1\.0 is installed: caravan lib install -L \S+ --default-index \S+ 'Caravan::Test::LibInfo>=0\.5,<2' has nothing to do$/m, "a range is quoted for the shell" or diag $app->stdout;

    $app->run_ok("lib", "info", "-L", "extlib", "--cooldown", "1d", @cpan, "Caravan::Test::LibInfo");
    like $app->stdout, qr{^release:    CARAVANTEST/Caravan-Test-LibInfo-1\.0\.tar\.gz \(\S+\), released 2010-01-01; latest 2\.0, held back by the cooldown \(its upload date isn't known yet; cooldown 1d\)$}m, "the cooldown passes the undated release over, and says so" or diag $app->stdout, $app->stderr;
    like $app->stdout, qr/^note: 1\.0 is installed: caravan lib install -L \S+ --default-index \S+ --cooldown 1d Caravan::Test::LibInfo has nothing to do$/m, "the install keeps the cooldown" or diag $app->stdout;
    $app->run_ok("lib", "info", "--json", "-L", "extlib", "--cooldown", "1d", @cpan, "Caravan::Test::LibInfo");
    is_deeply $json->($app)->{latest}, { version => "2.0", pathname => "C/CA/CARAVANTEST/Caravan-Test-LibInfo-2.0.tar.gz", held_back_by => "the cooldown (its upload date isn't known yet; cooldown 1d)" };

    $app->run("lib", "info", @cpan, "Caravan::Test::NoSuchModule");
    is $app->exit_code, 1, "a module no index has: exit 1";
    is $app->stdout, "";
    like $app->stderr, qr/^error: Caravan::Test::NoSuchModule isn't on \S+$/m or diag $app->stderr;
    $app->run("lib", "info", @cpan, 'Caravan::Test::LibInfo@9.9');
    is $app->exit_code, 1, "a version no index has: exit 1";
    like $app->stderr, qr/^error: Caravan::Test::LibInfo == 9\.9 isn't on /m or diag $app->stderr;
};

subtest '--dev' => sub {
    my $api = Path::Tiny->new($web->dir, "fastapi.metacpan.org/v1/download_url/Caravan::Test::LibInfo");
    $api->parent->mkpath;
    $api->spew(JSON::PP->new->encode({ download_url => "https://cpan.metacpan.org/authors/id/C/CA/CARAVANTEST/Caravan-Test-LibInfo-2.1-TRIAL.tar.gz", version => "2.1", distribution => "Caravan-Test-LibInfo", date => "2010-06-01T00:00:00" }));
    $app->run_ok("lib", "info", "-L", "extlib", "--dev", @cpan, "Caravan::Test::LibInfo");
    like $app->stdout, qr{\ACaravan::Test::LibInfo 2\.1\nrelease:    CARAVANTEST/Caravan-Test-LibInfo-2\.1-TRIAL\.tar\.gz }, "--dev: MetaCPAN's newest, a developer release" or diag $app->stdout, $app->stderr;
    like $app->stdout, qr/^note: caravan lib install -L \S+ --default-index \S+ --dev Caravan::Test::LibInfo upgrades 1\.0 to 2\.1$/m, "and the install keeps --dev" or diag $app->stdout;
    # a range only the developer release is in
    $app->run_ok("lib", "info", "-L", "extlib", "--dev", @cpan, 'Caravan::Test::LibInfo>2.0');
    like $app->stdout, qr{\ACaravan::Test::LibInfo 2\.1\nrelease:    CARAVANTEST/Caravan-Test-LibInfo-2\.1-TRIAL\.tar\.gz }, "--dev finds a release no stable one matches" or diag $app->stdout, $app->stderr;
    $app->run_ok("lib", "info", "-L", "extlib", @cpan, "Caravan::Test::LibInfo");
    like $app->stdout, qr/\ACaravan::Test::LibInfo 2\.0\n/, "not without --dev";
    $api->remove;
};

subtest 'targets that are not a module and a version' => sub {
    for my $t ("dist:CARAVANTEST/Caravan-Test-LibInfo-1.0.tar.gz", "./extlib", "https://example.com/Foo-1.0.tar.gz", "git+https://example.com/Foo.git", 'Caravan::Test::LibInfo@dist:CARAVANTEST/Caravan-Test-LibInfo-1.0.tar.gz') {
        $app->run("lib", "info", @cpan, $t);
        is $app->exit_code, 2, "$t: exit 2";
        like $app->stderr, qr/^error: .*caravan lib info takes a module and a version; caravan lib look SOURCE unpacks a source$/m, "names what it takes" or diag $app->stderr;
    }
    $app->run("lib", "info", @cpan, 'Caravan::Test::LibInfo@>=1');
    is $app->exit_code, 2;
    like $app->stderr, qr/^error: Caravan::Test::LibInfo\@>=1: a range goes right after the module: 'Caravan::Test::LibInfo>=1'$/m or diag $app->stderr;
    $app->run("lib", "info", "--meta", @cpan, "Caravan::Test::LibInfo");
    is $app->exit_code, 2, "there's no --meta";
};

subtest '--offline' => sub {
    # a file: index is read where it is
    $app->run_ok("lib", "info", "--offline", "-L", "extlib", @cpan, "Caravan::Test::LibInfo");
    like $app->stdout, qr{\ACaravan::Test::LibInfo 2\.0\nrelease:    CARAVANTEST/Caravan-Test-LibInfo-2\.0\.tar\.gz \(\S+\)\ninstalled: }, "the index's latest, with no date" or diag $app->stdout;
    $app->run_ok("lib", "info", "--offline", "--json", "-L", "extlib", "--cooldown", "1d", @cpan, 'Caravan::Test::LibInfo');
    my $j = $json->($app);
    is $j->{version}, "2.0", "the cooldown doesn't apply";
    is $j->{release_date}, undef;
    $app->run_ok("lib", "info", "--offline", "--json", "-L", "extlib", @cpan, 'Caravan::Test::LibInfo@2.0');
    $app->run("lib", "info", "--offline", "-L", "extlib", @cpan, 'Caravan::Test::LibInfo@1.0');
    is $app->exit_code, 1, "an older release isn't in the index";
    like $app->stderr, qr/^error: The cached index has Caravan::Test::LibInfo 2\.0, which isn't == 1\.0: older releases are looked up on CPAN's services, which --offline doesn't ask$/m or diag $app->stderr;

    # an index that was never fetched: nothing is cached, and nothing is asked
    $app->run("lib", "info", "--offline", "--default-index", "http://127.0.0.1:9/pan", "Caravan::Test::LibInfo");
    is $app->exit_code, 1, "no cached index: exit 1";
    like $app->stderr, qr{^error: No copy of the index http://127\.0\.0\.1:9/pan is cached yet: run `caravan lib info --default-index http://127\.0\.0\.1:9/pan Caravan::Test::LibInfo` once to fetch it$}m, "the command to run keeps the index" or diag $app->stderr;
    $app->run("lib", "info", "--offline", "--default-index", 'http://me:secret@127.0.0.1:9/pan', "Caravan::Test::LibInfo");
    unlike $app->stderr, qr/secret/, "credentials aren't printed";
    like $app->stderr, qr/is cached yet: run it once without --offline$/m or diag $app->stderr;

    # no perl is downloaded to answer
    for my $off ([], ["--offline"]) {
        $app->run("lib", "info", @$off, "--perl", "5.98.9", @cpan, "Caravan::Test::LibInfo");
        is $app->exit_code, 1, "@$off --perl with a version that isn't installed: exit 1";
        like $app->stderr, qr/perl 5\.98\.9 isn't installed and this command installs no perl: run `caravan perl install 5\.98\.9`/ or diag $app->stderr;
    }
    $app->run("lib", "info", "--offline", "--dev", @cpan, "Caravan::Test::LibInfo");
    is $app->exit_code, 2, "--offline and --dev don't go together";
};

subtest 'a private index' => sub {
    my $dark = Caravan::Test::Web->new;
    $dark->release('Caravan-Test-LibDark', '1.0');
    (my $darkpan = $dark->mirror) =~ s{/cpan\.metacpan\.org$}{/darkpan};
    rename "$dark->{dir}/cpan.metacpan.org", "$dark->{dir}/darkpan" or die $!;
    # its releases are on the stand-in MetaCPAN, so a date here would mean it was asked
    local $ENV{CARAVAN_TEST_WEB} = $dark->dir;
    for my $how (["--default-index", $darkpan], ["-i", $darkpan]) {
        $app->run_ok("lib", "info", "-L", "extlib", @$how, "Caravan::Test::LibDark");
        like $app->stdout, qr{\ACaravan::Test::LibDark 1\.0\nrelease:    CARAVANTEST/Caravan-Test-LibDark-1\.0\.tar\.gz \(\Q$darkpan\E\)\ninstalled: }, "$how->[0]: the index is named, and MetaCPAN isn't asked for a date" or diag $app->stdout, $app->stderr;
        $app->run_ok("lib", "info", "--json", "-L", "extlib", @$how, "Caravan::Test::LibDark");
        my $j = $json->($app);
        ok !$j->{source}{public}, "not public";
        is $j->{source}{index}, $darkpan;
        is $j->{release_date}, undef;
    }
};

subtest 'inside a project with indexes of its own' => sub {
    my $proj = cli(clean => 1);
    # the cpanfile is read as text, never run
    $proj->write_cpanfile("open my \$f, '>', 'ran' or die; mirror '$mirror';\nmirror '$mirror';\nrequires 'Caravan::Test::LibDep';\n");
    $proj->run_ok("lib", "info", "-L", "extlib", @cpan, "Caravan::Test::LibDep");
    ok !$proj->dir->child('ran')->exists, "the project's cpanfile isn't run";
    like $proj->stderr, qr/\Anote: this project's indexes don't apply to caravan lib: Caravan::Test::LibDep is looked up on public CPAN\. --default-index URL keeps names off public services; caravan info Caravan::Test::LibDep shows the project's pin\.\n\z/, "a note on stderr" or diag $proj->stderr;
    like $proj->stdout, qr/\ACaravan::Test::LibDep 0\.5\n/, "and the answer on stdout";
    $proj->run_ok("lib", "info", "--offline", "-L", "extlib", @cpan, "Caravan::Test::LibDep");
    is $proj->stderr, "", "no note under --offline, which asks no server";

    # a default index that replaces public CPAN keeps names private: no note
    my $dark = Caravan::Test::Web->new;
    $dark->release('Caravan-Test-LibDep', '0.7');
    (my $darkpan = $dark->mirror) =~ s{/cpan\.metacpan\.org$}{/darkpan};
    rename "$dark->{dir}/cpan.metacpan.org", "$dark->{dir}/darkpan" or die $!;
    $proj->run_ok("lib", "info", "-L", "extlib", "--default-index", $darkpan, "Caravan::Test::LibDep");
    is $proj->stderr, "", "no note with a private default index";
    like $proj->stdout, qr/\ACaravan::Test::LibDep 0\.7\n/;

    # a project with no indexes: no note
    my $plain = cli(clean => 1);
    $plain->write_cpanfile("requires 'Caravan::Test::LibDep';\n");
    $plain->run_ok("lib", "info", "-L", "extlib", @cpan, "Caravan::Test::LibDep");
    is $plain->stderr, "";
};

done_testing;
