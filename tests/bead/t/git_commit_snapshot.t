# bead: cpanfile.snapshot records the commit a cpanfile `git =>` source resolved to, in
# the dist's pathname line (git+URL?ref=REF#COMMIT, which Carton reads as any pathname),
# and every machine builds that commit: a branch that moved on doesn't change what a
# snapshot installs until `bead update` (PER-237).
use strict;
use Test::More;
use Bead::Test;
use Bead::Test::CLI 'carmel';

plan skip_all => "no git" unless `git --version` =~ /git/;
delete local $ENV{PERL_CPANM_OPT};

my $bead = Bead::Test::bead_bin();
my $one = cli(clean => 1);
my $repo = $one->dir->child('Gc-Dist.git');

sub git {
    my $out = `git -C $repo -c user.name=t -c user.email=t\@t @_`;
    $? == 0 or die "git @_ failed";
    chomp $out;
    $out;
}

sub commit_version {
    my $v = shift;
    $repo->child('lib/Bead/Test/Gc.pm')->spew(qq{package Bead::Test::Gc;\nour \$VERSION = "$v";\n1;\n});
    git("add", "-A");
    git("commit", "-qm", "v$v");
    git("rev-parse", "HEAD");
}

$repo->child('lib/Bead/Test')->mkpath;
$repo->child('Makefile.PL')->spew(qq{use ExtUtils::MakeMaker; WriteMakefile(NAME => "Bead::Test::Gc", VERSION_FROM => "lib/Bead/Test/Gc.pm");\n});
git("init", "-q", "-b", "main");
my $c1 = commit_version("1");
git("branch", "fix");

# the main CLI
sub bead_ok {
    my($app, @args) = @_;
    $app->cmd($bead, @args);
    local $Test::Builder::Level = $Test::Builder::Level + 1;
    is $app->exit_code, 0, "bead @args" or diag $app->stderr;
}

my $probe = sub {
    my $app = shift;
    bead_ok($app, "exec", "perl", "-MBead::Test::Gc", "-e", 'print $Bead::Test::Gc::VERSION');
    $app->stdout;
};
my $pathname = sub { ($_[0]->dir->child('cpanfile.snapshot')->slurp =~ /^    pathname: (git\+.*)$/m)[0] };

subtest 'no ref: the default branch\'s commit is recorded' => sub {
    my $app = cli(clean => 1);
    $app->write_cpanfile("requires 'Bead::Test::Gc', git => 'file://$repo';\n");
    bead_ok($app, "install");
    is $pathname->($app), "git+file://$repo#$c1", "git+URL#COMMIT";
    is $probe->($app), "1";
};

$one->write_cpanfile("requires 'Bead::Test::Gc', git => 'file://$repo', ref => 'fix';\n");
bead_ok($one, "install");
is $pathname->($one), "git+file://$repo?ref=fix#$c1", "a branch: git+URL?ref=REF#COMMIT";
my $snapshot = $one->dir->child('cpanfile.snapshot')->slurp;

# the branch moves on
git("checkout", "-q", "fix");
my $c2 = commit_version("2");
git("checkout", "-q", "main");

subtest 'another machine builds the recorded commit' => sub {
    for my $frozen (0, 1) {
        my $two = cli(clean => 1);
        $two->write_cpanfile($one->dir->child('cpanfile')->slurp);
        $two->write_file('cpanfile.snapshot', $snapshot);
        bead_ok($two, "install", $frozen ? "--frozen" : ());
        is $probe->($two), "1", "the snapshot's commit, not the branch's new one" . ($frozen ? " (--frozen)" : "");
        is $two->dir->child('cpanfile.snapshot')->slurp, $snapshot, "the snapshot is as it was";
    }
};

subtest 'bead carton follows it' => sub {
    my $two = cli(clean => 1);
    $two->write_cpanfile($one->dir->child('cpanfile')->slurp);
    $two->write_file('cpanfile.snapshot', $snapshot);
    bead_ok($two, "carton", "install", "--deployment");
    like $two->dir->child('local/lib/perl5/Bead/Test/Gc.pm')->slurp, qr/VERSION = "1"/, "the snapshot's commit in local/";
};

subtest 'bead install keeps the recorded commit where it\'s built' => sub {
    # nothing asks the repository: it's out of reach
    $repo->move("$repo.away");
    bead_ok($one, "install");
    Path::Tiny::path("$repo.away")->move("$repo");
    is $probe->($one), "1";
    is $pathname->($one), "git+file://$repo?ref=fix#$c1";
};

# the project in git, for bead diff
sub pgit {
    my $out = `git -C @{[$one->dir]} -c user.name=t -c user.email=t\@t @_`;
    $? == 0 or die "git @_ failed";
    $out;
}
pgit("init", "-q");
pgit("add", "cpanfile", "cpanfile.snapshot");
pgit("commit", "-qm", "snapshot");
my $short = sub { substr $_[0], 0, 7 };

subtest 'bead update Module takes the branch\'s new commit' => sub {
    bead_ok($one, "update", "Bead::Test::Gc");
    like $one->stdout . $one->stderr, qr/'fix' of file:\S+ is at \Q@{[$short->($c2)]}\E now \(was \Q@{[$short->($c1)]}\E\)/, "says the commit moved";
    like $one->stderr, qr/^ ~ Bead-Test-Gc 1 -> 2 \(\Q@{[$short->($c1)]} -> @{[$short->($c2)]}\E\)$/m, "the summary has the version and the commits";
    is $pathname->($one), "git+file://$repo?ref=fix#$c2", "the snapshot records it";
    is $probe->($one), "2";
    bead_ok($one, "diff", "--no-changes");
    is $one->stdout, "M Bead-Test-Gc (1 -> 2, @{[$short->($c1)]} -> @{[$short->($c2)]})\n", "bead diff: the version and the commits";
    pgit("commit", "-qam", "update");
    bead_ok($one, "update");
    like $one->stdout . $one->stderr, qr/is up to date: 'fix' of \S+ is still at \Q@{[$short->($c2)]}\E/, "nothing new";
    unlike $one->stderr, qr/^ ~ /m, "no changes in the summary";
};

subtest 'a new commit with the same version shows in bead diff and the summary' => sub {
    git("checkout", "-q", "fix");
    $repo->child('README')->spew("more\n");
    git("add", "-A");
    git("commit", "-qm", "readme");
    my $c3 = git("rev-parse", "HEAD");
    git("checkout", "-q", "main");
    bead_ok($one, "update", "Bead::Test::Gc");
    my $commits = "@{[$short->($c2)]} -> @{[$short->($c3)]}";
    like $one->stderr, qr/^ ~ Bead-Test-Gc 2: \Q$commits\E$/m, "the summary";
    is $pathname->($one), "git+file://$repo?ref=fix#$c3";
    bead_ok($one, "diff");
    is $one->stdout, "M Bead-Test-Gc (2: $commits)\n\nBead-Test-Gc 2: $commits: not from CPAN, no changelog to compare\n", "bead diff";
    bead_ok($one, "diff", "HEAD", "--no-changes");
    is $one->stdout, "M Bead-Test-Gc (2: $commits)\n", "bead diff REF";
    # Carmel's diff compares versions only
    bead_ok($one, "carmel", "diff");
    is $one->stdout, "", "bead carmel diff: the version is the same";
};

subtest 'an older snapshot without a commit' => sub {
    # as an older bead wrote it: an empty pathname; main is still at the snapshot's version
    (my $old = $snapshot) =~ s/^    pathname: git\+.*$/    pathname: /m;
    my $two = cli(clean => 1);
    $two->write_cpanfile("requires 'Bead::Test::Gc', git => 'file://$repo', ref => 'main';\n");
    $two->write_file('cpanfile.snapshot', $old);
    bead_ok($two, "install", "--frozen");
    like $two->stderr, qr/records no commit for Bead::Test::Gc .*building the commit 'main' names now/, "--frozen warns, and builds";
    is $probe->($two), "1";
    is $two->dir->child('cpanfile.snapshot')->slurp, $old, "--frozen doesn't write the snapshot";
    bead_ok($two, "install");
    is $pathname->($two), "git+file://$repo?ref=main#$c1", "bead install records the commit";
};

subtest 'an annotated tag and an abbreviated commit ID' => sub {
    git("tag", "-a", "-m", "v1", "v1", $c1);
    for my $ref ("v1", substr($c1, 0, 10)) {
        my $app = cli(clean => 1);
        $app->write_cpanfile("requires 'Bead::Test::Gc', git => 'file://$repo', ref => '$ref';\n");
        bead_ok($app, "install");
        is $pathname->($app), "git+file://$repo?ref=$ref#$c1", "$ref: the commit";
        is $probe->($app), "1";
    }
};

subtest '--frozen with a snapshot for another ref' => sub {
    my $two = cli(clean => 1);
    $two->write_cpanfile("requires 'Bead::Test::Gc', git => 'file://$repo', ref => 'main';\n");
    $two->write_file('cpanfile.snapshot', $snapshot);
    $two->cmd($bead, "install", "--frozen");
    isnt $two->exit_code, 0, "fails";
    like $two->stderr, qr/cpanfile\.snapshot has Bead::Test::Gc from file:\S+ 'fix' at \w+, and the cpanfile asks for file:\S+ 'main'/;
};

done_testing;
