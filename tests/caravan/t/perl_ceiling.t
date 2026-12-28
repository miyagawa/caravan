# caravan: a release whose own META needs a newer perl than the cpanfile's requires 'perl'
# fails the install, before it's configured, with every such release listed and the
# cpanfile line that keeps an older one. Nothing older is picked for it. With no
# requires 'perl', the newest is built, fails, and the error says which line keeps an
# older one. The releases are a stand-in CPAN (Caravan::Test::Web) whose newest needs perl
# 5.999, so this runs on any perl.
use strict;
use Test::More;
use Caravan::Test;
use Caravan::Test::CLI 'caravan';
use Caravan::Test::Web;
use Path::Tiny ();

my $web = Caravan::Test::Web->new;
$web->release('Caravan-Test-Ceiling', '1.0');
$web->release('Caravan-Test-Ceiling', '2.0', perl => '5.999');
# its newest needs a newer perl too, but MetaCPAN doesn't know that release yet (a fresh
# upload): only its META says so, once it's fetched
$web->release('Caravan-Test-CeilLate', '1.0');
$web->release('Caravan-Test-CeilLate', '2.0', perl => '5.999', undated => 1);
# a dist that needs it: the engine finds that requirement as it builds
$web->release('Caravan-Test-CeilUser', '1.0', requires => { 'Caravan::Test::CeilLate' => 0 });
# one that needs a newer perl than the cpanfile's, and runs on the perl in use
$web->release('Caravan-Test-CeilMid', '1.0');
$web->release('Caravan-Test-CeilMid', '2.0', perl => '5.010');
local $ENV{CARAVAN_TEST_WEB} = $web->dir;
my $mirror = $web->mirror;
(my $version = `perl -e 'printf "%vd", \$^V'`) or plan skip_all => "perl doesn't run";

my $cpanfile = sub { "mirror '$mirror';\nrequires 'perl', '5.008001';\n" . join "", map "requires $_;\n", @_ };
my $too_new = sub {
    my($dist, $module, $v, $perl) = @_;
    qr/^  \Q$dist\E needs perl \Q$perl\E; to skip it: requires '\Q$module\E', '< \Q$v\E';$/m;
};
my $allows = qr/^error: the cpanfile's requires 'perl' allows perl 5\.008001, and$/m;
my $fix = qr/^Change the cpanfile so \(an older release may need a newer perl too\), or raise requires 'perl'\.$/m;

subtest "caravan install: the newest needs a newer perl than the cpanfile's" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->("'Caravan::Test::CeilLate'"));
    $app->run("install", "-v");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, qr/^! Caravan-Test-CeilLate-2\.0 needs perl 5\.999, and the cpanfile's requires 'perl' allows 5\.008001$/m, "by 2.0's META, once it's fetched" or diag $app->stderr;
    unlike $app->stderr, qr/^(?:Configuring|Building) .*CeilLate-2\.0/m, "before it's configured";
    like $app->stderr, $allows, "the error says the cpanfile's perl";
    like $app->stderr, $too_new->('Caravan-Test-CeilLate-2.0', 'Caravan::Test::CeilLate', '2.0', '5.999'), "the release and the line that keeps an older one" or diag $app->stderr;
    like $app->stderr, $fix, "and what to do";
    unlike $app->stderr, qr/CeilLate-1\.0/, "no older release is tried";
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";

    # the line it gives
    $app->write_cpanfile($cpanfile->("'Caravan::Test::CeilLate', '< 2.0'"));
    $app->run("install");
    is $app->exit_code, 0, "with it, the install takes 1.0" or diag $app->stderr;
    like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-CeilLate-1\.0$/m, "and pins it";
    $app->run("exec", "perl", "-MCaravan::Test::CeilLate", "-e", 'print $Caravan::Test::CeilLate::VERSION');
    is $app->stdout, "1.0", "exec loads it" or diag $app->stderr;
};

subtest "caravan install: a dependency the engine finds, and two such releases at once" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile($cpanfile->("'Caravan::Test::CeilUser'", "'Caravan::Test::CeilMid'"));
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, $allows;
    like $app->stderr, $too_new->('Caravan-Test-CeilLate-2.0', 'Caravan::Test::CeilLate', '2.0', '5.999'), "the dependency's release" or diag $app->stderr;
    like $app->stderr, $too_new->('Caravan-Test-CeilMid-2.0', 'Caravan::Test::CeilMid', '2.0', '5.010'), "and the other, in the same run" or diag $app->stderr;
    is scalar(() = $app->stderr =~ /^error: the cpanfile's requires 'perl'/mg), 1, "in one list";
    like $app->stderr, qr/^error: Caravan-Test-CeilUser-1\.0 \(for Caravan::Test::CeilUser\) wasn't built: what it needs failed \(Caravan::Test::CeilLate\)$/m, "and what needed it" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest "caravan install: a build of a release that needs a newer perl than the cpanfile's" => sub {
    my $app = cli(clean => 1);
    # 2.0 runs on this perl, so it builds outside the project
    $app->run_ok("lib", "install", "-L", "l", "Caravan::Test::CeilMid\@2.0");
    $app->write_cpanfile($cpanfile->("'Caravan::Test::CeilMid'"));
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, $too_new->('Caravan-Test-CeilMid-2.0', 'Caravan::Test::CeilMid', '2.0', '5.010'), "by its build's MYMETA" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

subtest "caravan install: a build the walk takes and a release the engine fetches, in one list" => sub {
    my $app = cli(clean => 1);
    $app->run_ok("lib", "install", "-L", "l", "Caravan::Test::CeilMid\@2.0");
    $app->write_cpanfile($cpanfile->("'Caravan::Test::CeilMid'", "'Caravan::Test::CeilLate'"));
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    like $app->stderr, $too_new->('Caravan-Test-CeilMid-2.0', 'Caravan::Test::CeilMid', '2.0', '5.010'), "the build" or diag $app->stderr;
    like $app->stderr, $too_new->('Caravan-Test-CeilLate-2.0', 'Caravan::Test::CeilLate', '2.0', '5.999'), "and the fetched release" or diag $app->stderr;
    is scalar(() = $app->stderr =~ /^error: the cpanfile's requires 'perl'/mg), 1, "in one list";
};

subtest "caravan install: a pin another machine's snapshot keeps that needs a newer perl" => sub {
    $web->release('Caravan-Test-CeilPlain', '1.0');
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '5.010';\nrequires 'Caravan::Test::CeilPlain';\nrequires 'Caravan::Test::CeilMid';\n");
    $app->run_ok("install");
    # as if CeilPlain asked for CeilMid on another OS: the snapshot keeps its pin
    my $snapshot = $app->dir->child('cpanfile.snapshot');
    my $text = $snapshot->slurp;
    $text =~ s/^(  Caravan-Test-CeilPlain-1\.0\n(?:    .*\n)*?    requirements:\n)/$1      Caravan::Test::CeilMid 0\n/m or die "no requirements in:\n$text";
    $snapshot->spew($text);
    $app->write_cpanfile($cpanfile->("'Caravan::Test::CeilPlain'"));
    $app->run("install");
    isnt $app->exit_code, 0, "the cpanfile's perl lowered: fails";
    like $app->stderr, qr/^error: cpanfile\.snapshot isn't written: the cpanfile's requires 'perl' allows perl 5\.008001, and$/m or diag $app->stderr;
    like $app->stderr, $too_new->('Caravan-Test-CeilMid-2.0', 'Caravan::Test::CeilMid', '2.0', '5.010'), "naming the kept pin" or diag $app->stderr;
    is $snapshot->slurp, $text, "the snapshot is as it was";
};

subtest "caravan install: git sources that need a newer perl" => sub {
    plan skip_all => "no git" unless `git --version` =~ /git/;
    my @repos;
    for my $n (qw(GitA GitB)) {
        my $repo = Path::Tiny->tempdir;
        my %files = (
            'Makefile.PL' => qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Caravan::Test::Ceil$n", VERSION => "1.0");\n},
            'META.json' => qq{{"name":"Caravan-Test-Ceil$n","version":"1.0","meta-spec":{"version":2},"abstract":"t","author":["t"],"license":["perl_5"],"release_status":"stable","dynamic_config":0,"prereqs":{"runtime":{"requires":{"perl":"5.999"}}}}\n},
            "lib/Caravan/Test/Ceil$n.pm" => qq{package Caravan::Test::Ceil$n;\nour \$VERSION = "1.0";\n1;\n},
        );
        for (keys %files) { $repo->child($_)->parent->mkpath; $repo->child($_)->spew($files{$_}) }
        my @git = ("git", "-C", "$repo", "-c", "user.name=t", "-c", "user.email=t\@t");
        system(@git, "init", "-q") == 0 && system(@git, "add", "-A") == 0 && system(@git, "commit", "-qm", "one") == 0 or die;
        push @repos, [ $n, $repo ];
    }
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'perl', '5.008001';\n" . join "", map "requires 'Caravan::Test::Ceil$_->[0]', git => 'file://$_->[1]';\n", @repos);
    $app->run("install");
    isnt $app->exit_code, 0, "fails";
    for my $n (qw(GitA GitB)) {
        like $app->stderr, qr/^  Caravan-Test-Ceil$n-1\.0 needs perl 5\.999; change the cpanfile's source for Caravan::Test::Ceil$n \(its dist, url, git ref or path\)$/m, "$n: named by its META, with what to change" or diag $app->stderr;
    }
    unlike $app->stderr, qr/'< '/, "no empty version";
};

subtest "caravan install with no requires 'perl': the newest needs a newer perl" => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("mirror '$mirror';\nrequires 'Caravan::Test::Ceiling';\n");
    $app->run("install", "-v");
    isnt $app->exit_code, 0, "fails: it doesn't run on this perl";
    like $app->stderr, qr/^(?:Fetching|Configuring|Building) .*Caravan-Test-Ceiling-2\.0/m, "after trying 2.0";
    like $app->stderr, qr/^error: Caravan-Test-Ceiling-2\.0 \(for Caravan::Test::Ceiling\) needs perl 5\.999, and the perl in use is \Q$version\E\. To skip it, add requires 'Caravan::Test::Ceiling', '< 2\.0' to the cpanfile \(an older release may need a newer perl too\)$/m, "says why, and the line that fixes it" or diag $app->stderr;
    ok !$app->dir->child('cpanfile.snapshot')->exists, "no snapshot is written";
};

# caravan update with 1.0 pinned, when a 2.0 MetaCPAN doesn't know yet appears: taken when it
# runs on the cpanfile's perl; the update fails, the snapshot as it was, when its META
# says it doesn't
for my $case ([ "fits", undef ], [ "needs a newer perl", "5.999" ]) {
    my($what, $perl) = @$case;
    for my $args ([], ["Caravan::Test::CeilUp"], $perl ? (["Caravan::Test::CeilUp\@2.0"]) : ()) {
        subtest "caravan update @$args: a release MetaCPAN doesn't know yet that $what" => sub {
            my $web = Caravan::Test::Web->new;
            $web->release('Caravan-Test-CeilUp', '1.0');
            local $ENV{CARAVAN_TEST_WEB} = $web->dir;
            my $mirror = $web->mirror;
            my $app = cli(clean => 1);
            $app->write_cpanfile("mirror '$mirror';\nrequires 'perl', '5.008001';\nrequires 'Caravan::Test::CeilUp';\n");
            $app->run_ok("install");
            my $before = $app->dir->child('cpanfile.snapshot')->slurp;
            like $before, qr/^  Caravan-Test-CeilUp-1\.0$/m, "1.0 is pinned";
            $web->release('Caravan-Test-CeilUp', '2.0', undated => 1, $perl ? (perl => $perl) : ());
            $app->run("update", @$args);
            my $want = $perl ? "1.0" : "2.0";
            if ($perl) {
                isnt $app->exit_code, 0, "the update fails";
                like $app->stderr, $too_new->('Caravan-Test-CeilUp-2.0', 'Caravan::Test::CeilUp', '2.0', '5.999'), "saying why" or diag $app->stderr;
                is $app->dir->child('cpanfile.snapshot')->slurp, $before, "the snapshot is as it was";
            } else {
                is $app->exit_code, 0, "the update succeeds" or diag $app->stderr;
                like $app->dir->child('cpanfile.snapshot')->slurp, qr/^  Caravan-Test-CeilUp-2\.0$/m, "the snapshot has 2.0";
            }
            $app->run("exec", "perl", "-MCaravan::Test::CeilUp", "-e", 'print $Caravan::Test::CeilUp::VERSION');
            is $app->stdout, $want, "exec loads $want" or diag $app->stderr;
        };
    }
}

done_testing;
