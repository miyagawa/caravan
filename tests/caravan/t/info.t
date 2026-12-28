# caravan: caravan info MODULE describes a module as the project has it (PER-248): the dist and
# its pin, the build's metadata, the runtime requirements with the version in use, who
# requires it, and where it's built. It reads local files; --outdated asks the index.
# caravan show is gone. The releases are a stand-in CPAN (Caravan::Test::Web).
use strict;
use Test::More;
use JSON::PP ();
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;

my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-InfoDep', '0.5');
$web->release('Caravan-Test-Info', '1.0',
    abstract => 'A module to describe',
    requires => { 'Caravan::Test::InfoDep' => '0.2', 'Carp' => 0 },
    perl => '5.008',
    packages => { 'Caravan::Test::Info::Extra' => '0.1' },
    resources => { homepage => 'https://example.com/info', repository => { type => 'git', url => 'https://example.com/info.git' } },
    optional_features => { extra => { description => 'Extras', prereqs => { runtime => { requires => { 'Caravan::Test::InfoOpt' => '2' } } } } },
);
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;
my $cpanfile = "mirror '$mirror';\nrequires 'Caravan::Test::Info', '0.5';\nrequires 'Carp';\non test => sub { requires 'Caravan::Test::InfoDep' };\n";

my $app = cli(clean => 1);
$app->write_cpanfile($cpanfile);
$app->run_ok("install");

subtest 'a pinned module' => sub {
    $app->run_ok("info", "Caravan::Test::Info");
    my $out = $app->stdout;
    like $out, qr/\ACaravan::Test::Info 1\.0\nA module to describe\n/, "the module, its version and the abstract" or diag $out;
    like $out, qr{^pinned:     CARAVANTEST/Caravan-Test-Info-1\.0\.tar\.gz \(\S+\)   cpanfile: >= 0\.5$}m, "the pin, its index and the cpanfile's requirement";
    unlike $out, qr/^latest:/m, "no latest line when the pin is the latest";
    like $out, qr/^license:    perl_5$/m;
    like $out, qr/^author:     test$/m;
    like $out, qr{^homepage:   https://example\.com/info$}m;
    like $out, qr{^repository: https://example\.com/info\.git$}m;
    like $out, qr/^perl:       >= 5\.008$/m;
    like $out, qr/^requires:\n  Caravan::Test::InfoDep >= 0\.2 +0\.5\n  Carp +core\n  also: [^\n]*configure \d[^\n]*, feature extra 1 \(--all lists them\)$/m, "runtime requirements with the version in use, other phases and features counted" or diag $out;
    like $out, qr/^required by:\n  cpanfile +Caravan::Test::Info >= 0\.5$/m, "the cpanfile requires it";
    like $out, qr/^provides:   2 packages \(--all lists them\)$/m;
    like $out, qr{^build:      \S+/builds/\S+/CARAVANTEST/Caravan-Test-Info-1\.0$}m;
    like $out, qr/^sha256:     [0-9a-f]{12}$/m;
    unlike $out, qr/^note:/m, "no notes for a pinned, built dist";
    is $app->stderr, "", "nothing on stderr";

    $app->run_ok("info", "--all", "Caravan::Test::Info");
    like $app->stdout, qr/^  configure requires:\n    ExtUtils::MakeMaker\S* +core$/m, "--all lists the other phases" or diag $app->stdout;
    like $app->stdout, qr/^  feature extra:\n    Caravan::Test::InfoOpt >= 2 +not pinned$/m, "and the optional features'";
    like $app->stdout, qr{^provides:   2 packages\n  Caravan::Test::Info 1\.0 +lib/Caravan/Test/Info\.pm\n  Caravan::Test::Info::Extra 0\.1 +lib/Caravan/Test/Info/Extra\.pm$}m, "and each package";
};

subtest 'a module that is not the main module, and one required by another dist' => sub {
    $app->run_ok("info", "Caravan/Test/Info/Extra.pm");
    like $app->stdout, qr/\ACaravan::Test::Info::Extra 0\.1 in Caravan-Test-Info-1\.0\n/, "Foo/Bar.pm is Foo::Bar; the header names its dist" or diag $app->stdout;
    like $app->stdout, qr{^provides:   2 packages, Caravan::Test::Info::Extra in lib/Caravan/Test/Info/Extra\.pm \(--all lists them\)$}m;

    $app->run_ok("info", "Caravan::Test::InfoDep");
    like $app->stdout, qr/^required by:\n  cpanfile +Caravan::Test::InfoDep \[test\]\n  Caravan-Test-Info 1\.0 +Caravan::Test::InfoDep >= 0\.2$/m, "the cpanfile's test requirement and the dist that requires it" or diag $app->stdout;
    like $app->stdout, qr/^requires:   nothing at run time\n  also: /m or diag $app->stdout;
};

subtest '--path' => sub {
    $app->run_ok("info", "--path", "Caravan::Test::Info");
    like $app->stdout, qr{\A\S+/CARAVANTEST/Caravan-Test-Info-1\.0\n\z}, "only the build directory";
    my $dir = $app->stdout =~ s/\n\z//r;
    ok -d "$dir/blib", "which is the build";
    $app->run("info", "--path", "--json", "Caravan::Test::Info");
    is $app->exit_code, 2, "--path doesn't go with --json";
};

subtest '--json' => sub {
    $app->run_ok("info", "--json", "Caravan::Test::Info");
    my $j = eval { JSON::PP->new->decode($app->stdout) } or diag $@, $app->stdout;
    is $j->{module}, "Caravan::Test::Info";
    is $j->{version}, "1.0";
    is_deeply $j->{dist}, { name => "Caravan-Test-Info", version => "1.0", main_module => "Caravan::Test::Info", pathname => "C/CA/CARAVANTEST/Caravan-Test-Info-1.0.tar.gz" };
    is $j->{source}{type}, "index";
    ok exists $j->{source}{git} && !defined $j->{source}{git}, "a field that doesn't apply is null";
    is $j->{requirement}, ">= 0.5";
    is $j->{abstract}, "A module to describe";
    is_deeply $j->{license}, ["perl_5"];
    is $j->{resources}{repository}, "https://example.com/info.git";
    is $j->{metadata_from}, "MYMETA.json";
    is $j->{perl}, ">= 5.008";
    my %req = map { ("$_->{phase} $_->{relationship} $_->{module}" => $_) } @{ $j->{requires} };
    is_deeply $req{"runtime requires Caravan::Test::InfoDep"}, { module => "Caravan::Test::InfoDep", phase => "runtime", relationship => "requires", requirement => ">= 0.2", feature => undef, have => { version => "0.5", dist => "Caravan-Test-InfoDep-0.5", core => JSON::PP::false } };
    my ($opt) = grep { $_->{module} eq "Caravan::Test::InfoOpt" } @{ $j->{requires} };
    is_deeply $opt, { module => "Caravan::Test::InfoOpt", phase => "runtime", relationship => "requires", requirement => ">= 2", feature => "extra", have => undef }, "an optional feature's requirement, with the feature's name";
    ok $req{"runtime requires Carp"}{have}{core}, "Carp is core's";
    ok $req{"configure requires ExtUtils::MakeMaker"}, "every phase is in the JSON";
    is_deeply $j->{required_by}, [{ by => "cpanfile", dist => undef, version => undef, module => "Caravan::Test::Info", phase => "runtime", relationship => "requires", requirement => ">= 0.5", feature => undef, feature_selected => undef }];
    is scalar @{ $j->{provides} }, 2;
    like $j->{build}, qr{^/.*Caravan-Test-Info-1\.0$}, "a full path";
    like $j->{sha256}, qr/^[0-9a-f]{64}$/;
    is $j->{latest}{version}, "1.0", "the index copy's release";
    is $j->{outdated}, undef;
    is $j->{installed}, undef;
};

subtest 'a module left to core' => sub {
    $app->run_ok("info", "Carp");
    like $app->stdout, qr/\ACarp [\d._]+\ncore:       perl [\d.]+, not pinned   cpanfile: any version\nfile:       \S+Carp\.pm\n/, "core's version and file" or diag $app->stdout;
    like $app->stdout, qr/^required by:\n  cpanfile +Carp\n  Caravan-Test-Info 1\.0 +Carp$/m or diag $app->stdout;
    like $app->stdout, qr/^note: the snapshot leaves Carp to the perl; caravan lib info Carp describes CPAN's release$/m;
    $app->run_ok("info", "--json", "Carp");
    my $j = JSON::PP->new->decode($app->stdout);
    is $j->{source}{type}, "core";
    ok $j->{core}{used};
    is $j->{dist}, undef;
    $app->run("info", "--path", "Carp");
    is $app->exit_code, 1;
    like $app->stderr, qr/^error: Carp is left to perl's core in this project: there's no build of it$/m;
};

subtest 'not in the project, and usage errors' => sub {
    $app->run("info", "Caravan::Test::Infoo");
    is $app->exit_code, 1, "exit 1";
    is $app->stdout, "";
    like $app->stderr, qr/^error: Caravan::Test::Infoo isn't in this project\. caravan lib info Caravan::Test::Infoo looks it up on the index\.\nDid you mean: caravan info Caravan::Test::Info$/m or diag $app->stderr;

    $app->run("info", 'Caravan::Test::Info@1.0');
    is $app->exit_code, 2, "a version is a usage error";
    like $app->stderr, qr/^error: caravan info shows the project's pin and takes a module name alone: caravan info Caravan::Test::Info\ncaravan lib info Caravan::Test::Info\@1\.0 describes a release\n\nUsage: caravan info /m or diag $app->stderr;

    $app->run("info");
    is $app->exit_code, 2, "no module";

    for my $cmd (["show", "Caravan::Test::Info"], ["help", "show"]) {
        $app->run(@$cmd);
        is $app->exit_code, 2, "caravan @$cmd: exit 2";
        like $app->stderr, qr/^error: caravan show is now `caravan info`: caravan info MODULE describes the module, and caravan info --path MODULE prints its build directory$/m;
    }
};

subtest 'a newer release' => sub {
    $web->release('Caravan-Test-Info', '2.0');
    $app->run_ok("info", "Caravan::Test::Info");
    like $app->stdout, qr/^pinned: .*\nlatest:     2\.0 \(in caravan's index copy; --outdated checks the index\)$/m, "latest, from the index copy" or diag $app->stdout;

    $app->run_ok("info", "--outdated", "Caravan::Test::Info");
    like $app->stdout, qr/^newer:      2\.0  `caravan update Caravan::Test::Info` takes it$/m, "--outdated: as caravan list --outdated words it" or diag $app->stdout;
    unlike $app->stdout, qr/^latest:/m;
    unlike $app->stdout, qr/caravan info --outdated/, "and the note doesn't point to --outdated";

    $app->run_ok("info", "--outdated", "--json", "Caravan::Test::Info");
    my $j = JSON::PP->new->decode($app->stdout);
    is_deeply $j->{outdated}, { version => "2.0", update_takes_it => JSON::PP::true, held_back_by => undef };
    is $j->{latest}{pathname}, "C/CA/CARAVANTEST/Caravan-Test-Info-2.0.tar.gz";

    $app->run_ok("info", "--outdated", "Caravan::Test::InfoDep");
    like $app->stdout, qr/^newer:      none: 0\.5 is the latest release$/m or diag $app->stdout;

    # the cpanfile caps it
    $app->write_cpanfile($cpanfile =~ s/'0\.5'/'<2'/r);
    $app->run_ok("info", "--outdated", "Caravan::Test::Info");
    like $app->stdout, qr/^newer:      2\.0  held back by the cpanfile's Caravan::Test::Info < 2; /m or diag $app->stdout;
    $app->write_cpanfile($cpanfile);
};

subtest 'before caravan install has built it' => sub {
    my $fresh = cli(clean => 1);
    $fresh->write_cpanfile($cpanfile);
    $app->dir->child($_)->copy($fresh->dir->child($_)) for "cpanfile.snapshot", "cpanfile.snapshot.sha256";
    $fresh->run_ok("info", "Caravan::Test::Info");
    my $out = $fresh->stdout;
    like $out, qr/\ACaravan::Test::Info 1\.0\npinned:     CARAVANTEST\/Caravan-Test-Info-1\.0\.tar\.gz /, "the snapshot's pin" or diag $out, $fresh->stderr;
    like $out, qr/^requires \(configure, build and runtime, as cpanfile\.snapshot has them\):\n  Caravan::Test::InfoDep >= 0\.2 +0\.5\n/m, "the snapshot's requirements" or diag $out;
    like $out, qr/^required by:\n  cpanfile +Caravan::Test::Info >= 0\.5$/m;
    like $out, qr/^build:      not built: run caravan install \(the abstract, license and requirements by phase come from the build\)$/m;
    $fresh->run("info", "--path", "Caravan::Test::Info");
    is $fresh->exit_code, 1, "--path: exit 1 when it isn't built";
    like $fresh->stderr, qr/^error: Caravan::Test::Info isn't built yet: run caravan install$/m;
    $fresh->run_ok("info", "--json", "Caravan::Test::Info");
    my $j = JSON::PP->new->decode($fresh->stdout);
    is $j->{metadata_from}, "cpanfile.snapshot";
    is $j->{build}, undef;
    is $j->{requires}[0]{phase}, undef, "the snapshot's list has no phases";
};

subtest 'sources in the cpanfile, and local/' => sub {
    my $src = cli(clean => 1);
    my $tar = $web->dir . "/cpan.metacpan.org/authors/id/C/CA/CARAVANTEST/Caravan-Test-InfoDep-0.5.tar.gz";
    $src->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Info', dist => 'CARAVANTEST/Caravan-Test-Info-1.0.tar.gz';\nrequires 'Caravan::Test::InfoDep', url => 'file://$tar';\n");
    $src->run_ok("install", "--local");
    $src->run_ok("info", "Caravan::Test::Info");
    like $src->stdout, qr{^pinned:     CARAVANTEST/Caravan-Test-Info-1\.0\.tar\.gz \(dist: in the cpanfile\)}m, "a dist: source" or diag $src->stdout;
    like $src->stdout, qr{^local:      local/lib/perl5/Caravan/Test/Info\.pm$}m, "the copy in local/";
    $src->run_ok("info", "Caravan::Test::InfoDep");
    like $src->stdout, qr{^pinned:     file://\S+/Caravan-Test-InfoDep-0\.5\.tar\.gz }m, "a url source" or diag $src->stdout;
    $src->run_ok("info", "--json", "Caravan::Test::InfoDep");
    my $j = JSON::PP->new->decode($src->stdout);
    is $j->{source}{type}, "url";
    is $j->{source}{url}, "file://$tar";
    $src->run_ok("info", "--outdated", "Caravan::Test::InfoDep");
    like $src->stdout, qr/^newer:      not checked: it comes from the cpanfile's source, not an index$/m, "--outdated doesn't call a source's pin the latest release" or diag $src->stdout;
    is $j->{local}, "local/lib/perl5/Caravan/Test/InfoDep.pm";
};

subtest 'what the snapshot does not pin' => sub {
    # the artifact repository has a build of Caravan::Test::InfoSide (another install's), and
    # the cpanfile now asks for it, but the snapshot is the one from before
    $web->release('Caravan-Test-InfoSide', '1.0');
    my $side = cli(clean => 1);
    $side->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::InfoDep';\n");
    $side->run_ok("install");
    my %before = map { ($_ => $side->dir->child($_)->slurp) } "cpanfile.snapshot", "cpanfile.snapshot.sha256";
    $side->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::InfoDep';\nrequires 'Caravan::Test::InfoSide';\n");
    $side->run_ok("install");
    $side->dir->child($_)->spew($before{$_}) for keys %before;
    $side->run("info", "Caravan::Test::InfoSide");
    is $side->exit_code, 1, "a build in the repository isn't the project's pin: exit 1";
    is $side->stdout, "";
    like $side->stderr, qr/^error: Caravan::Test::InfoSide is in the cpanfile but not in cpanfile\.snapshot: run caravan install$/m or diag $side->stderr;
    $side->run("info", "--path", "Caravan::Test::InfoSide");
    is $side->exit_code, 1, "nor does --path print it";

    # a core module asked for at a version the perl's own doesn't reach isn't left to core
    $side->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::InfoDep';\nrequires 'Carp', '999';\n");
    $side->run("info", "Carp");
    is $side->exit_code, 1, "core's version doesn't satisfy the cpanfile: exit 1";
    like $side->stderr, qr/^error: Carp is in the cpanfile but not in cpanfile\.snapshot: run caravan install$/m or diag $side->stderr;
};

subtest 'cpanfile features' => sub {
    my $feat = cli(clean => 1);
    $feat->write_cpanfile("mirror '$mirror';\nrequires 'Carp';\nfeature 'dep', 'The dep' => sub { requires 'Caravan::Test::InfoDep', '0.3' };\n");
    $feat->run_ok("install");
    $feat->run_ok("info", "Caravan::Test::InfoDep");
    like $feat->stdout, qr/^required by:\n  cpanfile +Caravan::Test::InfoDep >= 0\.3 \(feature dep, not selected\)$/m, "a feature's requirement names the feature" or diag $feat->stdout;
    $feat->run_ok("info", "--json", "Caravan::Test::InfoDep");
    my $j = JSON::PP->new->decode($feat->stdout);
    is $j->{required_by}[0]{feature}, "dep";
    ok !$j->{required_by}[0]{feature_selected}, "not selected";
    $feat->run_ok("install", "--feature", "dep");
    $feat->run_ok("info", "Caravan::Test::InfoDep");
    like $feat->stdout, qr/^  cpanfile +Caravan::Test::InfoDep >= 0\.3 \(feature dep\)$/m, "selected" or diag $feat->stdout;
};

subtest 'no perl is installed for it' => sub {
    my $pin = cli(clean => 1);
    $pin->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::InfoDep';\n");
    $pin->run_ok("install");
    $pin->dir->child(".perl-version")->spew("5.98.9\n");
    $pin->run("info", "Caravan::Test::InfoDep");
    isnt $pin->exit_code, 0, "a pinned perl that isn't installed: an error";
    like $pin->stderr, qr/perl 5\.98\.9 isn't installed and this command installs no perl: run `caravan perl install 5\.98\.9`/, "says so, and downloads nothing" or diag $pin->stderr;
    unlike $pin->stderr, qr/installing it/;
};

subtest 'the aliases' => sub {
    for my $tool (qw(carton carmel)) {
        $app->run($tool, "show", "Caravan::Test::Info");
        is $app->exit_code, 0, "caravan $tool show" or diag $app->stderr;
        like $app->stdout, qr/\ACaravan::Test::Info 1\.0\n/, "runs caravan info";
    }
    $app->run("carmel", "info", "Caravan::Test::Info");
    like $app->stdout, qr/\ACaravan::Test::Info 1\.0\n/, "carmel info too";
};

done_testing;
